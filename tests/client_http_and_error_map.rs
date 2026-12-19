//! Real loopback HTTP integration tests for `DocketClient` and `client/error_map`.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use sage_docket::client::DocketClient;
use sage_docket::error::DocketError;
use serde_json::{json, Value};
use tokio::net::TcpListener;

const TEST_SECRET: &str = "tok-super-secret-xyz";

#[derive(Clone, Default)]
struct Scripted {
    next: Arc<Mutex<(StatusCode, String)>>,
    last_headers: Arc<Mutex<Vec<(String, String)>>>,
}

impl Scripted {
    fn set(&self, status: StatusCode, body: impl Into<String>) {
        let mut slot = self.next.lock().expect("lock next");
        *slot = (status, body.into());
    }

    fn header(&self, name: &str) -> Option<String> {
        let headers = self.last_headers.lock().expect("lock headers");
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    }
}

async fn scripted_handler(
    State(state): State<Scripted>,
    headers: HeaderMap,
    _uri: Uri,
) -> Response {
    {
        let mut saved = state.last_headers.lock().expect("lock headers");
        saved.clear();
        for (k, v) in &headers {
            if let Ok(s) = v.to_str() {
                saved.push((k.as_str().to_owned(), s.to_owned()));
            }
        }
    }
    let (status, body) = state.next.lock().expect("lock next").clone();
    Response::builder()
        .status(status)
        .body(Body::from(body))
        .expect("build response")
}

async fn spawn_server(state: Scripted) -> (String, tokio::task::JoinHandle<()>) {
    let app = Router::new()
        .route("/health", get(scripted_handler))
        .route("/api/docket/v1/ops", get(scripted_handler))
        .route("/api/docket/v1/ops/{op}", post(scripted_handler))
        .route("/api/docket/v1/stream", get(scripted_handler))
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), handle)
}

fn event_json(seq: i64) -> String {
    json!({
        "seq": seq,
        "ticket": format!("ALP-{seq}"),
        "at": 1_000 + seq,
        "actor": "owner-1",
        "kind": "ticket.filed",
        "payload": { "ok": true }
    })
    .to_string()
}

#[tokio::test]
async fn client_ops_health_stream_ndjson_and_secret_redaction() {
    let state = Scripted::default();
    let (url, server) = spawn_server(state.clone()).await;
    let client = DocketClient::new(&url)
        .with_session(TEST_SECRET)
        .with_fingerprint(json!({ "host": "h1" }));

    for bad in ["", "../x", "a/b", "a?b", "a b"] {
        let err = client
            .op(bad, json!({}), None)
            .await
            .expect_err("unsafe op must fail");
        assert!(matches!(err, DocketError::Validation(_)), "{bad}: {err:?}");
    }

    state.set(StatusCode::OK, r#"{"ok":true}"#);
    assert_eq!(client.health().await.expect("health")["ok"], true);
    assert_eq!(client.ops().await.expect("ops")["ok"], true);

    let out = client
        .op("ticket-list", json!({}), Some("cid-1"))
        .await
        .expect("op ok");
    assert_eq!(out["ok"], true);
    assert_eq!(
        state.header("authorization").as_deref(),
        Some("Bearer tok-super-secret-xyz")
    );
    assert_eq!(state.header("idempotency-key").as_deref(), Some("cid-1"));
    assert!(state.header("x-badge-fingerprint").is_some());

    state.set(StatusCode::OK, "   ");
    assert_eq!(client.health().await.expect("empty body"), Value::Null);

    state.set(StatusCode::OK, format!("not-json {TEST_SECRET}"));
    let err = client.health().await.expect_err("invalid json");
    assert!(matches!(err, DocketError::BadRequest(ref msg) if !msg.contains(TEST_SECRET)));

    state.set(StatusCode::OK, "");
    assert!(client.stream(0, 10).await.expect("empty stream").is_empty());

    let e1 = event_json(1);
    let e2 = event_json(2);
    state.set(StatusCode::OK, format!("[{e1},{e2}]"));
    assert_eq!(client.stream(0, 10).await.expect("array").len(), 2);

    state.set(StatusCode::OK, format!(r#"{{"events":[{e1}]}}"#));
    assert_eq!(client.stream(0, 10).await.expect("events wrap").len(), 1);

    state.set(StatusCode::OK, format!(r#"{{"items":[{e2}]}}"#));
    assert_eq!(client.stream(0, 10).await.expect("items wrap").len(), 1);

    state.set(StatusCode::OK, format!("{e1}\n\n{e2}\n"));
    assert_eq!(client.stream(0, 10).await.expect("ndjson").len(), 2);

    state.set(StatusCode::OK, r#"{"unexpected":true}"#);
    assert!(matches!(
        client.stream(0, 10).await.expect_err("no array"),
        DocketError::BadRequest(_)
    ));

    state.set(StatusCode::OK, format!(r#"["{TEST_SECRET}"]"#));
    let err = client.stream(0, 10).await.expect_err("bad array item");
    assert!(matches!(err, DocketError::BadRequest(ref msg) if !msg.contains(TEST_SECRET)));

    state.set(StatusCode::OK, format!("bad-ndjson {TEST_SECRET}"));
    let err = client.stream(0, 10).await.expect_err("bad ndjson");
    assert!(matches!(err, DocketError::BadRequest(ref msg) if !msg.contains(TEST_SECRET)));

    server.abort();
}

#[tokio::test]
async fn client_maps_every_http_status_nested_error_and_plain_text_fallback() {
    let state = Scripted::default();
    let (url, server) = spawn_server(state.clone()).await;
    let client = DocketClient::new(&url).with_session(TEST_SECRET);

    state.set(
        StatusCode::BAD_REQUEST,
        r#"{"code":"validation_error","detail":"bad input"}"#,
    );
    assert!(matches!(
        client.health().await.expect_err("400 validation json"),
        DocketError::Validation(msg) if msg == "bad input"
    ));

    state.set(StatusCode::BAD_REQUEST, "validation_error: bad field");
    assert!(matches!(
        client.health().await.expect_err("400 validation text"),
        DocketError::Validation(_)
    ));

    state.set(StatusCode::BAD_REQUEST, "nope");
    assert!(matches!(
        client.health().await.expect_err("400 plain"),
        DocketError::BadRequest(msg) if msg == "nope"
    ));

    state.set(StatusCode::BAD_REQUEST, "");
    assert!(matches!(
        client.health().await.expect_err("400 empty"),
        DocketError::BadRequest(msg) if msg == "HTTP 400"
    ));

    state.set(
        StatusCode::UNAUTHORIZED,
        format!(r#"{{"message":"denied {TEST_SECRET}"}}"#),
    );
    assert!(matches!(
        client.health().await.expect_err("401"),
        DocketError::Unauthorized(msg) if msg.contains("***") && !msg.contains(TEST_SECRET)
    ));

    state.set(
        StatusCode::FORBIDDEN,
        r#"{"error":{"code":"door_closed","detail":"missing (docket:claim)"}}"#,
    );
    assert!(matches!(
        client.health().await.expect_err("403 door nested"),
        DocketError::DoorClosed { door, .. } if door == "docket:claim"
    ));

    state.set(StatusCode::FORBIDDEN, "door_closed: ()");
    assert!(matches!(
        client.health().await.expect_err("403 door empty parens"),
        DocketError::DoorClosed { door, .. } if door == "docket:unknown"
    ));

    state.set(
        StatusCode::FORBIDDEN,
        "guest_wall blocks in_house project for badge visitor-7.",
    );
    assert!(matches!(
        client.health().await.expect_err("403 guest_wall in_house"),
        DocketError::GuestWall { audience, badge }
            if audience == "in_house" && badge == "visitor-7"
    ));

    state.set(StatusCode::FORBIDDEN, "guest_wall guest badge ");
    assert!(matches!(
        client.health().await.expect_err("403 guest_wall empty badge"),
        DocketError::GuestWall { audience, badge }
            if audience == "guest" && badge == "unknown"
    ));

    state.set(StatusCode::FORBIDDEN, r#"{"reason":"no access"}"#);
    assert!(matches!(
        client.health().await.expect_err("403 generic"),
        DocketError::Forbidden(msg) if msg == "no access"
    ));

    state.set(StatusCode::NOT_FOUND, r#"{"detail":"missing"}"#);
    assert!(matches!(
        client.health().await.expect_err("404"),
        DocketError::NotFound(_)
    ));
    state.set(StatusCode::CONFLICT, r#"{"detail":"dup"}"#);
    assert!(matches!(
        client.health().await.expect_err("409"),
        DocketError::Conflict(_)
    ));
    state.set(StatusCode::SERVICE_UNAVAILABLE, r#"{"detail":"down"}"#);
    assert!(matches!(
        client.health().await.expect_err("503"),
        DocketError::BadgeUnavailable(_)
    ));
    state.set(StatusCode::INTERNAL_SERVER_ERROR, "boom");
    assert!(matches!(
        client.health().await.expect_err("500"),
        DocketError::BadgeUnavailable(msg) if msg == "HTTP 500: boom"
    ));
    state.set(StatusCode::IM_A_TEAPOT, "tea");
    assert!(matches!(
        client.health().await.expect_err("418"),
        DocketError::BadRequest(msg) if msg == "HTTP 418: tea"
    ));

    state.set(
        StatusCode::PAYLOAD_TOO_LARGE,
        r#"{"limit":1024,"actual":2048}"#,
    );
    assert!(matches!(
        client.health().await.expect_err("413 num"),
        DocketError::TooLarge {
            limit: 1024,
            actual: 2048
        }
    ));
    state.set(
        StatusCode::PAYLOAD_TOO_LARGE,
        r#"{"limit":"1024","actual":"2048"}"#,
    );
    assert!(matches!(
        client.health().await.expect_err("413 str"),
        DocketError::TooLarge {
            limit: 1024,
            actual: 2048
        }
    ));
    state.set(
        StatusCode::PAYLOAD_TOO_LARGE,
        r#"{"error":{"max_bytes":"512","size":"999"}}"#,
    );
    assert!(matches!(
        client.health().await.expect_err("413 nested"),
        DocketError::TooLarge {
            limit: 512,
            actual: 999
        }
    ));
    state.set(
        StatusCode::PAYLOAD_TOO_LARGE,
        "limit 256 exceeded with 400 bytes",
    );
    assert!(matches!(
        client.health().await.expect_err("413 text two nums"),
        DocketError::TooLarge {
            limit: 256,
            actual: 400
        }
    ));
    state.set(StatusCode::PAYLOAD_TOO_LARGE, "cap 128");
    assert!(matches!(
        client.health().await.expect_err("413 text one num"),
        DocketError::TooLarge {
            limit: 128,
            actual: 128
        }
    ));

    server.abort();
    let closed_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind closed");
    let closed_addr = closed_listener.local_addr().expect("closed addr");
    drop(closed_listener);
    let dead = DocketClient::new(format!("http://{closed_addr}")).with_session(TEST_SECRET);
    assert!(matches!(
        dead.health().await.expect_err("closed port"),
        DocketError::BadgeUnavailable(msg) if !msg.contains(TEST_SECRET)
    ));
}
