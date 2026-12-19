use std::sync::{Arc, Mutex};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use super::*;

const SECRET: &str = "super-secret-token-123";

#[derive(Clone, Default)]
struct Captured {
    uri: String,
    authorization: Option<String>,
    fingerprint: Option<String>,
    idempotency: Option<String>,
    body: Option<Value>,
}

#[derive(Default)]
struct MockState {
    last: Option<Captured>,
    error: Option<(u16, Value)>,
}

struct MockServer {
    base_url: String,
    state: Arc<Mutex<MockState>>,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

fn lock_state(state: &Arc<Mutex<MockState>>) -> std::sync::MutexGuard<'_, MockState> {
    match state.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn header_str(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

fn capture(state: &Arc<Mutex<MockState>>, uri: &Uri, headers: &HeaderMap, body: Option<Value>) {
    let cap = Captured {
        uri: uri.to_string(),
        authorization: header_str(headers, "authorization"),
        fingerprint: header_str(headers, "x-badge-fingerprint"),
        idempotency: header_str(headers, "idempotency-key"),
        body,
    };
    lock_state(state).last = Some(cap);
}

fn respond(state: &Arc<Mutex<MockState>>, success: Value) -> Response {
    let guard = lock_state(state);
    match &guard.error {
        Some((status, body)) => {
            let code = StatusCode::from_u16(*status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            (code, Json(body.clone())).into_response()
        }
        None => (StatusCode::OK, Json(success)).into_response(),
    }
}

async fn op_handler(
    State(state): State<Arc<Mutex<MockState>>>,
    Path(name): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    capture(&state, &uri, &headers, Some(body.clone()));
    respond(&state, json!({"ok": true, "op": name, "echo": body}))
}

async fn ops_handler(
    State(state): State<Arc<Mutex<MockState>>>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    capture(&state, &uri, &headers, None);
    respond(&state, json!({"ops": ["ticket-file", "claim"]}))
}

async fn stream_handler(
    State(state): State<Arc<Mutex<MockState>>>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    capture(&state, &uri, &headers, None);
    respond(
        &state,
        json!([{
            "seq": 7,
            "ticket": "AB-3",
            "at": 123,
            "actor": "alice",
            "kind": "filed",
            "payload": {"x": 1}
        }]),
    )
}

async fn health_handler(
    State(state): State<Arc<Mutex<MockState>>>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    capture(&state, &uri, &headers, None);
    respond(&state, json!({"ok": true, "service": "docket"}))
}

async fn start_mock() -> MockServer {
    let state = Arc::new(Mutex::new(MockState::default()));
    let app = Router::new()
        .route("/api/docket/v1/ops/{name}", post(op_handler))
        .route("/api/docket/v1/ops", get(ops_handler))
        .route("/api/docket/v1/stream", get(stream_handler))
        .route("/health", get(health_handler))
        .with_state(state.clone());
    let listener = match tokio::net::TcpListener::bind("127.0.0.1:0").await {
        Ok(l) => l,
        Err(e) => panic!("bind mock: {e}"),
    };
    let addr = match listener.local_addr() {
        Ok(a) => a,
        Err(e) => panic!("local addr: {e}"),
    };
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    MockServer {
        base_url: format!("http://{addr}"),
        state,
        handle,
    }
}

fn captured(server: &MockServer) -> Captured {
    match lock_state(&server.state).last.clone() {
        Some(c) => c,
        None => panic!("no request captured"),
    }
}

fn set_error(server: &MockServer, status: u16, body: Value) {
    lock_state(&server.state).error = Some((status, body));
}

fn ok<T>(result: Result<T>, ctx: &str) -> T {
    match result {
        Ok(v) => v,
        Err(e) => panic!("{ctx}: expected ok, got {e:?}"),
    }
}

fn err<T>(result: Result<T>, ctx: &str) -> DocketError {
    match result {
        Ok(_) => panic!("{ctx}: expected error, got ok"),
        Err(e) => e,
    }
}

fn client(server: &MockServer) -> DocketClient {
    DocketClient::new(server.base_url.clone())
        .with_session(SECRET)
        .with_fingerprint(json!({"badge": "alice", "v": 1}))
}

#[tokio::test]
async fn op_sends_headers_body_and_path() {
    let server = start_mock().await;
    let cl = client(&server);
    let payload = json!({"title": "hello"});
    let out = ok(
        cl.op("ticket-file", payload.clone(), Some("cmd-42")).await,
        "op",
    );
    assert_eq!(out["ok"], json!(true));
    assert_eq!(out["echo"], payload);
    let cap = captured(&server);
    assert_eq!(cap.uri, "/api/docket/v1/ops/ticket-file");
    assert_eq!(
        cap.authorization.as_deref(),
        Some(format!("Bearer {SECRET}").as_str())
    );
    let expected_fp = match serde_json::to_string(&json!({"badge": "alice", "v": 1})) {
        Ok(s) => s,
        Err(e) => panic!("fp serialize: {e}"),
    };
    assert_eq!(cap.fingerprint.as_deref(), Some(expected_fp.as_str()));
    assert_eq!(cap.idempotency.as_deref(), Some("cmd-42"));
    assert_eq!(cap.body, Some(payload));
}

#[tokio::test]
async fn op_omits_idempotency_when_none_or_empty() {
    let server = start_mock().await;
    let cl = client(&server);
    ok(cl.op("claim", json!({}), None).await, "op none");
    assert_eq!(captured(&server).idempotency, None);
    ok(cl.op("claim", json!({}), Some("")).await, "op empty");
    assert_eq!(captured(&server).idempotency, None);
    ok(cl.op("claim", json!({}), Some("cmd-9")).await, "op some");
    assert_eq!(captured(&server).idempotency.as_deref(), Some("cmd-9"));
}

#[tokio::test]
async fn no_headers_without_session_or_fingerprint() {
    let server = start_mock().await;
    let cl = DocketClient::new(server.base_url.clone());
    ok(cl.ops().await, "ops anon");
    let cap = captured(&server);
    assert_eq!(cap.authorization, None);
    assert_eq!(cap.fingerprint, None);
    assert_eq!(cap.idempotency, None);
}

#[tokio::test]
async fn ops_health_and_stream() {
    let server = start_mock().await;
    let cl = client(&server);
    let ops = ok(cl.ops().await, "ops");
    assert!(ops["ops"].is_array());
    assert_eq!(captured(&server).uri, "/api/docket/v1/ops");
    assert_eq!(
        captured(&server).authorization.as_deref(),
        Some(format!("Bearer {SECRET}").as_str())
    );

    let health = ok(cl.health().await, "health");
    assert_eq!(health["ok"], json!(true));
    assert_eq!(health["service"], json!("docket"));
    assert_eq!(captured(&server).uri, "/health");

    let events = ok(cl.stream(5, 10).await, "stream");
    assert_eq!(events.len(), 1);
    let ev = &events[0];
    assert_eq!(ev.seq, 7);
    assert_eq!(ev.ticket.as_str(), "AB-3");
    assert_eq!(ev.actor.as_str(), "alice");
    assert_eq!(ev.kind, "filed");
    let uri = captured(&server).uri;
    assert!(uri.contains("after=5"), "uri={uri}");
    assert!(uri.contains("limit=10"), "uri={uri}");
}

#[tokio::test]
async fn maps_status_and_codes_to_errors() {
    let server = start_mock().await;
    let cl = client(&server);

    set_error(
        &server,
        401,
        json!({"code": "unauthorized", "detail": "missing badge"}),
    );
    match err(cl.op("claim", json!({}), None).await, "401") {
        DocketError::Unauthorized(m) => assert!(m.contains("missing badge"), "m={m}"),
        other => panic!("expected Unauthorized, got {other:?}"),
    }

    set_error(
        &server,
        403,
        json!({"code": "door_closed", "door": "docket:claim", "detail": "no claim right"}),
    );
    match err(cl.op("claim", json!({}), None).await, "door") {
        DocketError::DoorClosed { door, detail } => {
            assert_eq!(door, "docket:claim");
            assert!(detail.contains("no claim right"), "detail={detail}");
        }
        other => panic!("expected DoorClosed, got {other:?}"),
    }

    set_error(
        &server,
        403,
        json!({"code": "guest_wall", "audience": "in_house", "badge": "visitor-1"}),
    );
    match err(cl.op("ticket-show", json!({}), None).await, "guest") {
        DocketError::GuestWall { audience, badge } => {
            assert_eq!(audience, "in_house");
            assert_eq!(badge, "visitor-1");
        }
        other => panic!("expected GuestWall, got {other:?}"),
    }

    set_error(
        &server,
        403,
        json!({"code": "forbidden", "detail": "no self review"}),
    );
    match err(cl.op("accept", json!({}), None).await, "forbidden") {
        DocketError::Forbidden(m) => assert!(m.contains("no self review"), "m={m}"),
        other => panic!("expected Forbidden, got {other:?}"),
    }

    set_error(
        &server,
        404,
        json!({"code": "not_found", "detail": "missing ticket"}),
    );
    match err(cl.op("ticket-show", json!({}), None).await, "404") {
        DocketError::NotFound(m) => assert!(m.contains("missing ticket"), "m={m}"),
        other => panic!("expected NotFound, got {other:?}"),
    }

    set_error(
        &server,
        409,
        json!({"code": "conflict", "detail": "stale epoch"}),
    );
    match err(cl.op("renew", json!({}), None).await, "409") {
        DocketError::Conflict(m) => assert!(m.contains("stale epoch"), "m={m}"),
        other => panic!("expected Conflict, got {other:?}"),
    }

    set_error(
        &server,
        413,
        json!({"code": "payload_too_large", "limit": 32768, "actual": 40000}),
    );
    match err(cl.op("ticket-describe", json!({}), None).await, "413") {
        DocketError::TooLarge { limit, actual } => {
            assert_eq!(limit, 32768);
            assert_eq!(actual, 40000);
        }
        other => panic!("expected TooLarge, got {other:?}"),
    }

    set_error(
        &server,
        503,
        json!({"code": "badge_unavailable", "detail": "badge office down"}),
    );
    match err(cl.op("claim", json!({}), None).await, "503") {
        DocketError::BadgeUnavailable(m) => assert!(m.contains("badge office down"), "m={m}"),
        other => panic!("expected BadgeUnavailable, got {other:?}"),
    }

    set_error(
        &server,
        400,
        json!({"code": "validation_error", "detail": "title is empty"}),
    );
    match err(cl.op("ticket-file", json!({}), None).await, "validation") {
        DocketError::Validation(m) => assert!(m.contains("title is empty"), "m={m}"),
        other => panic!("expected Validation, got {other:?}"),
    }

    set_error(
        &server,
        400,
        json!({"code": "bad_request", "detail": "malformed payload"}),
    );
    match err(cl.op("ticket-file", json!({}), None).await, "bad request") {
        DocketError::BadRequest(m) => assert!(m.contains("malformed payload"), "m={m}"),
        other => panic!("expected BadRequest, got {other:?}"),
    }
}

#[tokio::test]
async fn nested_error_objects_are_decoded() {
    let server = start_mock().await;
    let cl = client(&server);
    set_error(
        &server,
        403,
        json!({"error": {"code": "door_closed", "door": "docket:review", "message": "closed"}}),
    );
    match err(cl.op("accept", json!({}), None).await, "nested door") {
        DocketError::DoorClosed { door, detail } => {
            assert_eq!(door, "docket:review");
            assert!(detail.contains("closed"), "detail={detail}");
        }
        other => panic!("expected DoorClosed, got {other:?}"),
    }
}

#[tokio::test]
async fn errors_never_contain_session_secret() {
    let server = start_mock().await;
    let cl = client(&server);
    let leaked = format!("token={SECRET}");
    set_error(
        &server,
        401,
        json!({"code": "unauthorized", "detail": leaked}),
    );
    let e = err(cl.op("claim", json!({}), None).await, "redacted");
    let rendered = e.to_string();
    assert!(!rendered.contains(SECRET), "secret leaked: {rendered}");
    assert!(rendered.contains("***"), "not redacted: {rendered}");

    set_error(
        &server,
        403,
        json!({"code": "guest_wall", "audience": "guest", "badge": SECRET}),
    );
    let e = err(
        cl.op("ticket-show", json!({}), None).await,
        "redacted guest",
    );
    assert!(
        !e.to_string().contains(SECRET),
        "secret leaked in guest wall: {e}"
    );
}

#[tokio::test]
async fn stream_decodes_raw_array() {
    let server = start_mock().await;
    let cl = DocketClient::new(server.base_url.clone());
    let events = ok(cl.stream(0, 1).await, "stream raw");
    assert_eq!(events.len(), 1);
}

#[tokio::test]
async fn op_rejects_traversal_and_unsafe_chars_before_http_dispatch() {
    let server = start_mock().await;
    let cl = client(&server);
    for bad in [
        "../../stream",
        "foo/bar",
        "foo\\bar",
        "foo..bar",
        "claim?x=1",
        "claim#frag",
        "",
    ] {
        let result = cl.op(bad, json!({}), None).await;
        assert!(
            matches!(result, Err(DocketError::Validation(_))),
            "expected Validation for {bad:?}, got {result:?}"
        );
        assert!(
            lock_state(&server.state).last.is_none(),
            "HTTP request must not be sent for {bad:?}"
        );
    }
}
