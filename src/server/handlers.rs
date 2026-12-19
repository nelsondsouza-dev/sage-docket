//! HTTP handlers: health, the operation endpoint, and the event stream.

use std::collections::HashMap;

use axum::body::{to_bytes, Body};
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::badge_client::BadgeClient;
use crate::badge_stream;
use crate::doors::{self, Right};
use crate::error::{DocketError, Result};
use crate::types::{Caller, ProjectKey, TicketEvent, TicketId, MAX_PAGE_LIMIT};

use super::auth::{
    badge_for, bearer_token_or_unauthorized, clock_now, error_response, header_command_id,
    parse_payload, payload_command_id, stream_watermark,
};
use super::{AppState, DEFAULT_STREAM_LIMIT, MAX_REQUEST_BODY_BYTES};

pub(super) async fn health() -> Json<Value> {
    Json(json!({"ok": true, "service": "docket"}))
}

pub(super) async fn list_ops() -> Json<Value> {
    let ops: Vec<Value> = crate::ops::OP_SPECS
        .iter()
        .map(|spec| {
            json!({
                "name": spec.name,
                "right": spec.right,
                "summary": spec.summary,
            })
        })
        .collect();
    Json(json!({ "ops": ops }))
}

pub(super) async fn run_op(
    State(state): State<AppState>,
    Path(name): Path<String>,
    headers: HeaderMap,
    request: Request,
) -> Response {
    // Bearer extraction and the fail-closed badge check happen before any
    // body work at all.
    let token = match bearer_token_or_unauthorized(&headers) {
        Ok(token) => token,
        Err(err) => return error_response(&err, ""),
    };
    let client = badge_for(&state.config, &headers);
    let mut caller = match client.check(&token).await {
        Ok(caller) => caller,
        Err(err) => return error_response(&err, &token),
    };

    // Header command id wins; the JSON payload fallback is read after parsing.
    let header_command_id = header_command_id(&headers);
    let payload = match read_payload(request).await {
        Ok(payload) => payload,
        Err(err) => return error_response(&err, &token),
    };
    let command_id = header_command_id.or_else(|| payload_command_id(&payload));

    if crate::ops::find_op(&name).is_none() {
        return error_response(
            &DocketError::NotFound(format!("unknown operation: {name}")),
            &token,
        );
    }

    if name == "claim" {
        if let Err(err) = settle_claim_stream(&state, &client, &mut caller, &token).await {
            return error_response(&err, &token);
        }
    }

    let now = clock_now(&state.config);
    match crate::ops::dispatch(
        state.store.as_ref(),
        &caller,
        &name,
        &payload,
        command_id.as_deref(),
        now,
    ) {
        Ok(value) => (StatusCode::OK, Json(value)).into_response(),
        Err(err) => error_response(&err, &token),
    }
}

async fn read_payload(request: Request) -> Result<Value> {
    let body = to_bytes(request.into_body(), MAX_REQUEST_BODY_BYTES)
        .await
        .map_err(|err| DocketError::BadRequest(format!("could not read request body: {err}")))?;
    parse_payload(&body)
}

async fn settle_claim_stream(
    state: &AppState,
    client: &BadgeClient,
    caller: &mut Caller,
    token: &str,
) -> Result<()> {
    // New claims fail closed unless badge-stream health is fresh. Reads,
    // releases and every other operation never call this gate. A first-ever
    // claim may establish health with its own poll; once a timestamp exists,
    // an age beyond the bound refuses this claim before it can mutate.
    let now = clock_now(&state.config);
    let store = state.store.as_ref();
    if badge_stream::last_successful_sync(store)?.is_some() {
        if let Err(err) = badge_stream::require_fresh_sync(store, now) {
            let msg = format!("claim refused: stale badge stream: {err}");
            tracing::warn!("{msg}");
            // Best-effort refresh so claims recover after the stream returns.
            let _ = badge_stream::poll_once(client, store, &caller.badge, token, now).await;
            return Err(err);
        }
    }

    // Settle pending badge revocation events before a claim so ordering is
    // preserved (`ConsumerFreesOnlyEarlierClaims`) and the claim watermark is
    // the live stream watermark. A failed poll must refuse the new claim.
    if let Err(err) =
        badge_stream::poll_once(client, state.store.as_ref(), &caller.badge, token, now).await
    {
        let msg = format!("claim badge stream poll failed: {err}");
        tracing::warn!("{msg}");
        return Err(DocketError::BadgeUnavailable(
            "badge stream poll failed; refusing new claim".into(),
        ));
    }
    if let Err(err) = badge_stream::require_fresh_sync(state.store.as_ref(), now) {
        let msg = format!("claim refused: stale badge stream: {err}");
        tracing::warn!("{msg}");
        return Err(err);
    }
    if let Ok(seq) = stream_watermark(state.store.as_ref()) {
        caller.current_stream_seq = caller.current_stream_seq.max(seq);
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
pub(super) struct StreamParams {
    after: Option<i64>,
    limit: Option<usize>,
}

pub(super) async fn read_stream(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<StreamParams>,
) -> Response {
    let token = match bearer_token_or_unauthorized(&headers) {
        Ok(token) => token,
        Err(err) => return error_response(&err, ""),
    };
    let client = badge_for(&state.config, &headers);
    let caller = match client.check(&token).await {
        Ok(caller) => caller,
        Err(err) => return error_response(&err, &token),
    };

    if let Err(err) = doors::require_right(&caller, Right::Read) {
        return error_response(&err, &token);
    }

    let after = params.after.unwrap_or(0);
    let limit = params
        .limit
        .unwrap_or(DEFAULT_STREAM_LIMIT)
        .min(MAX_PAGE_LIMIT);
    let (events, next_seq) = match read_visible_events(state.store.as_ref(), &caller, after, limit)
    {
        Ok(result) => result,
        Err(err) => return error_response(&err, &token),
    };

    if accepts_sse(&headers) {
        return sse_response(&events);
    }

    (
        StatusCode::OK,
        Json(json!({ "events": events, "next_seq": next_seq })),
    )
        .into_response()
}

/// Read one page of visible events, advancing the cursor over every scanned
/// event (bounded to `limit` raw rows per request) so hidden events can never
/// stall a reader. Hidden identities and payloads are never disclosed; only
/// visible events reach the body.
fn read_visible_events(
    store: &crate::store::DocketStore,
    caller: &Caller,
    after: i64,
    limit: usize,
) -> Result<(Vec<TicketEvent>, i64)> {
    let scanned = store.events_after(after, limit)?;
    let next_seq = scanned.iter().map(|event| event.seq).fold(after, i64::max);
    let mut visible = Vec::with_capacity(scanned.len());
    let mut ticket_projects: HashMap<TicketId, Option<ProjectKey>> = HashMap::new();
    let mut project_visibility: HashMap<ProjectKey, bool> = HashMap::new();
    for event in scanned {
        let project_opt = match ticket_projects.get(&event.ticket) {
            Some(cached) => cached.clone(),
            None => {
                let project = store.get_ticket(&event.ticket).ok().map(|t| t.project);
                ticket_projects.insert(event.ticket.clone(), project.clone());
                project
            }
        };
        let Some(project_key) = project_opt else {
            continue;
        };
        let allowed = match project_visibility.get(&project_key) {
            Some(&cached) => cached,
            None => {
                let allowed = store
                    .get_project(&project_key)
                    .map(|project| crate::ops::project_visible(caller, &project))
                    .unwrap_or(false);
                project_visibility.insert(project_key, allowed);
                allowed
            }
        };
        if allowed {
            visible.push(event);
        }
    }
    Ok((visible, next_seq))
}

fn accepts_sse(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.to_ascii_lowercase().contains("text/event-stream"))
        .unwrap_or(false)
}

fn sse_response(events: &[TicketEvent]) -> Response {
    let mut body = String::new();
    for event in events {
        if let Ok(data) = serde_json::to_string(event) {
            body.push_str("event: docket\n");
            body.push_str("data: ");
            body.push_str(&data);
            body.push_str("\n\n");
        }
    }
    let mut response = (StatusCode::OK, Body::from(body)).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
