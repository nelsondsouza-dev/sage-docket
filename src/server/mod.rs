//! HTTP front-end for the docket: badges authorize, operations dispatch.

mod auth;
mod handlers;
mod middleware;

#[cfg(test)]
mod tests;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::middleware::from_fn;
use axum::routing::{get, post};
use axum::Router;
use tokio::sync::oneshot;

use crate::badge_client::BadgeClient;
use crate::badge_stream;
use crate::error::Result;
use crate::store::DocketStore;
use crate::types::BadgeId;

use handlers::{health, list_ops, read_stream, run_op};
use middleware::{require_allowed_host, security_headers};

pub(super) const MAX_REQUEST_BODY_BYTES: usize = 1_048_576;
const STREAM_POLL_INTERVAL_MS: u64 = 250;
pub(super) const DEFAULT_STREAM_LIMIT: usize = 50;

pub type ClockFn = Arc<dyn Fn() -> i64 + Send + Sync>;

#[derive(Clone)]
pub struct ServerConfig {
    pub bind_addr: SocketAddr,
    pub badge_client: BadgeClient,
    pub stream_secret: Option<String>,
    pub clock: ClockFn,
}

pub struct RunningServer {
    pub addr: SocketAddr,
    shutdown_tx: Option<oneshot::Sender<()>>,
    poller_tx: Option<oneshot::Sender<()>>,
}

impl RunningServer {
    pub async fn shutdown(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(tx) = self.poller_tx.take() {
            let _ = tx.send(());
        }
    }
}

#[derive(Clone)]
struct AppState {
    store: Arc<DocketStore>,
    config: ServerConfig,
}

pub fn router(store: Arc<DocketStore>, config: ServerConfig) -> Router {
    let state = AppState { store, config };
    Router::new()
        .route("/health", get(health))
        .route("/api/docket/v1/ops", get(list_ops))
        .route("/api/docket/v1/ops/{name}", post(run_op))
        .route("/api/docket/v1/stream", get(read_stream))
        .with_state(state)
        // Added first, so the security-header layer (added last) wraps it and
        // decorates even the 403 host-refusal response.
        .layer(from_fn(require_allowed_host))
        .layer(from_fn(security_headers))
}

pub async fn spawn_server(store: Arc<DocketStore>, config: ServerConfig) -> Result<RunningServer> {
    let listener = tokio::net::TcpListener::bind(config.bind_addr).await?;
    let addr = listener.local_addr()?;
    let (tx, rx) = oneshot::channel();
    let app = router(store.clone(), config.clone());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = rx.await;
            })
            .await;
    });

    let poller_tx = if let Some(secret) = config.stream_secret.clone() {
        match BadgeId::parse("system") {
            Ok(actor) => {
                let (ptx, prx) = oneshot::channel();
                tokio::spawn(poll_badge_stream(
                    config.badge_client.clone(),
                    store,
                    secret,
                    actor,
                    config.clock.clone(),
                    prx,
                ));
                Some(ptx)
            }
            Err(_) => None,
        }
    } else {
        None
    };

    Ok(RunningServer {
        addr,
        shutdown_tx: Some(tx),
        poller_tx,
    })
}

async fn poll_badge_stream(
    client: BadgeClient,
    store: Arc<DocketStore>,
    secret: String,
    actor: BadgeId,
    clock: ClockFn,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut ticker = tokio::time::interval(Duration::from_millis(STREAM_POLL_INTERVAL_MS));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            _ = ticker.tick() => {
                let now = clock();
                if let Err(err) = badge_stream::poll_once(
                    &client,
                    store.as_ref(),
                    &actor,
                    &secret,
                    now,
                )
                .await
                {
                    let msg = format!("background badge stream poll failed: {err}");
                    tracing::warn!("{msg}");
                }
            }
        }
    }
}
