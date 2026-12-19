use std::sync::atomic::{AtomicUsize, Ordering};

use axum::extract::{Query, State};
use axum::http::HeaderMap as AxumHeaderMap;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::auth::error_json;
use super::middleware::host_allowed;
use super::*;
use crate::badge_stream;
use crate::error::DocketError;
use crate::store::tickets::FileTicketInput;
use crate::types::{Audience, Priority, ProjectKey, TicketId};

const SECRET: &str = "super-secret-token-123";

fn ok<T>(result: Result<T>, ctx: &str) -> T {
    match result {
        Ok(value) => value,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

fn badge_header(headers: &AxumHeaderMap) -> String {
    headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .trim_start_matches("Bearer ")
        .to_owned()
}

async fn mock_check(headers: AxumHeaderMap, Json(_body): Json<Value>) -> (StatusCode, Json<Value>) {
    let token = badge_header(&headers);
    if token == "expired-secret-token" {
        return (
            StatusCode::UNAUTHORIZED,
            Json(
                json!({"ok": false, "refusal": {"code": "session_not_live", "cause": "session is not live", "fix": "re-authenticate"}}),
            ),
        );
    }
    if token == "forbidden-secret-token" {
        return (
            StatusCode::FORBIDDEN,
            Json(
                json!({"ok": false, "refusal": {"code": "door_closed", "cause": "not allowed here", "fix": "request access"}}),
            ),
        );
    }
    let (kind, doors) = if token == "owner-secret-token" {
        ("owner", json!([]))
    } else if token == "no-read-secret-token" {
        ("member", json!([]))
    } else if token == "visitor-secret-token" {
        (
            "visitor",
            json!([{"service": "docket", "scope": {"kind": "all"}, "right": "read"}]),
        )
    } else if token == "doc-read-secret-token" {
        (
            "member",
            json!([{
                "service": "docket",
                "scope": {"kind": "project", "slug": "DOC"},
                "right": "read"
            }]),
        )
    } else {
        (
            "member",
            json!([
                {"service": "docket", "scope": {"kind": "all"}, "right": "read"},
                {"service": "docket", "scope": {"kind": "all"}, "right": "claim"}
            ]),
        )
    };
    (
        StatusCode::OK,
        Json(json!({
            "badge": {"id": "badge-42", "handle": "alice", "kind": kind},
            "session": {"id": "sess-1"},
            "doors": doors
        })),
    )
}

#[derive(Debug, Deserialize)]
struct MockStreamQuery {
    after: Option<i64>,
}

async fn mock_stream(
    State(counter): State<Arc<AtomicUsize>>,
    Query(query): Query<MockStreamQuery>,
) -> Json<Value> {
    counter.fetch_add(1, Ordering::SeqCst);
    let after = query.after.unwrap_or(0);
    if after < 42 {
        Json(json!({
            "events": [{"seq": 42, "at": 111, "kind": "badge.suspended", "badge": "badge-42", "payload": {}}],
            "next_seq": 42
        }))
    } else {
        Json(json!({"events": [], "next_seq": after}))
    }
}

async fn spawn_mock_badge() -> (String, Arc<AtomicUsize>) {
    let counter = Arc::new(AtomicUsize::new(0));
    let app = Router::new()
        .route("/api/badge/v1/check", post(mock_check))
        .route("/api/badge/v1/stream", get(mock_stream))
        .with_state(counter.clone());
    let listener = match tokio::net::TcpListener::bind("127.0.0.1:0").await {
        Ok(listener) => listener,
        Err(err) => panic!("bind mock badge: {err}"),
    };
    let addr = match listener.local_addr() {
        Ok(addr) => addr,
        Err(err) => panic!("mock badge addr: {err}"),
    };
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), counter)
}

async fn failing_stream() -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({
            "ok": false,
            "refusal": {
                "code": "badge_unavailable",
                "cause": "stream down",
                "fix": "retry later"
            }
        })),
    )
}

async fn spawn_mock_badge_failing_stream() -> String {
    let app = Router::new()
        .route("/api/badge/v1/check", post(mock_check))
        .route("/api/badge/v1/stream", get(failing_stream));
    let listener = match tokio::net::TcpListener::bind("127.0.0.1:0").await {
        Ok(listener) => listener,
        Err(err) => panic!("bind failing mock badge: {err}"),
    };
    let addr = match listener.local_addr() {
        Ok(addr) => addr,
        Err(err) => panic!("failing mock badge addr: {err}"),
    };
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

fn closed_badge_url() -> String {
    let listener = match std::net::TcpListener::bind("127.0.0.1:0") {
        Ok(listener) => listener,
        Err(err) => panic!("bind probe: {err}"),
    };
    let port = match listener.local_addr() {
        Ok(addr) => addr.port(),
        Err(err) => panic!("probe addr: {err}"),
    };
    drop(listener);
    format!("http://127.0.0.1:{port}")
}

fn test_config(badge_url: String) -> ServerConfig {
    ServerConfig {
        bind_addr: "127.0.0.1:0"
            .parse()
            .unwrap_or_else(|_| panic!("test bind addr")),
        badge_client: BadgeClient::new(badge_url),
        stream_secret: None,
        clock: Arc::new(|| 1_700_000_000_000),
    }
}

async fn start(store: Arc<DocketStore>, config: ServerConfig) -> (RunningServer, String) {
    let server = match spawn_server(store, config).await {
        Ok(server) => server,
        Err(err) => panic!("spawn server: {err}"),
    };
    let base = format!("http://{}", server.addr);
    (server, base)
}

async fn stop(server: &mut RunningServer) {
    server.shutdown().await;
}

fn assert_security_headers(headers: &reqwest::header::HeaderMap) {
    assert_eq!(
        headers
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        headers.get("x-frame-options").and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
    assert_eq!(
        headers.get("referrer-policy").and_then(|v| v.to_str().ok()),
        Some("no-referrer")
    );
    assert_eq!(
        headers
            .get("content-security-policy")
            .and_then(|v| v.to_str().ok()),
        Some("default-src 'self'; script-src 'none'")
    );
}

async fn json_body(resp: reqwest::Response, ctx: &str) -> (u16, Value, reqwest::header::HeaderMap) {
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let text = match resp.text().await {
        Ok(text) => text,
        Err(err) => panic!("{ctx} body read: {err}"),
    };
    let value = match serde_json::from_str::<Value>(&text) {
        Ok(value) => value,
        Err(err) => panic!("{ctx} body not json ({err}): {text}"),
    };
    (status, value, headers)
}

fn seed_store() -> Arc<DocketStore> {
    let store = Arc::new(ok(DocketStore::open_in_memory(), "store"));
    let key = ok(ProjectKey::parse("AB"), "project key");
    ok(
        store.create_project(
            key.clone(),
            "ab".to_owned(),
            "AB project".to_owned(),
            Audience::InHouse,
            1_000,
        ),
        "create project",
    );
    let actor = ok(BadgeId::parse("badge-42"), "actor");
    ok(
        store.file_ticket(
            &actor,
            FileTicketInput {
                project: key,
                title: "Seeded ticket".to_owned(),
                description: "details".to_owned(),
                plan: "plan".to_owned(),
                priority: Priority::Medium,
                labels: Vec::new(),
                assignee: None,
                sprint: None,
                commit: true,
                blockers: Vec::new(),
            },
            1_000,
        ),
        "file ticket",
    );
    store
}

fn seed_visible_stream_store() -> Arc<DocketStore> {
    let store = Arc::new(ok(DocketStore::open_in_memory(), "store"));
    let actor = ok(BadgeId::parse("badge-42"), "actor");
    for (key, slug, audience, title) in [
        ("DOC", "doc", Audience::InHouse, "internal ticket"),
        ("GST", "gst", Audience::Guest, "guest ticket"),
    ] {
        let key = ok(ProjectKey::parse(key), "project key");
        ok(
            store.create_project(
                key.clone(),
                slug.to_owned(),
                format!("{key} project"),
                audience,
                1_000,
            ),
            "create project",
        );
        ok(
            store.file_ticket(
                &actor,
                FileTicketInput {
                    project: key,
                    title: title.to_owned(),
                    description: "details".to_owned(),
                    plan: "plan".to_owned(),
                    priority: Priority::Medium,
                    labels: Vec::new(),
                    assignee: None,
                    sprint: None,
                    commit: true,
                    blockers: Vec::new(),
                },
                1_000,
            ),
            "file ticket",
        );
    }
    store
}

#[tokio::test]
async fn missing_bearer_fails_before_bad_json() {
    let (mock, _counter) = spawn_mock_badge().await;
    let (mut server, base) = start(seed_store(), test_config(mock)).await;
    let resp = reqwest::Client::new()
        .post(format!("{base}/api/docket/v1/ops/ticket-file"))
        .header("content-type", "application/json")
        .body("not json{{")
        .send()
        .await;
    let resp = match resp {
        Ok(resp) => resp,
        Err(err) => panic!("request: {err}"),
    };
    let (status, value, headers) = json_body(resp, "missing bearer").await;
    assert_eq!(status, 401);
    assert_eq!(value["code"], json!("unauthorized"));
    let message = value["message"].as_str().unwrap_or("");
    assert!(message.contains("bearer"), "message: {message}");
    assert!(
        !message.contains("invalid JSON"),
        "body parsed first: {message}"
    );
    assert_security_headers(&headers);
    stop(&mut server).await;
}

#[tokio::test]
async fn unreachable_badge_fails_closed_before_bad_json() {
    let (mut server, base) = start(seed_store(), test_config(closed_badge_url())).await;
    let resp = reqwest::Client::new()
        .post(format!("{base}/api/docket/v1/ops/ticket-file"))
        .bearer_auth(SECRET)
        .header("content-type", "application/json")
        .body("not json{{")
        .send()
        .await;
    let resp = match resp {
        Ok(resp) => resp,
        Err(err) => panic!("request: {err}"),
    };
    let (status, value, headers) = json_body(resp, "unreachable badge").await;
    assert_eq!(status, 503, "value: {value}");
    assert_eq!(value["code"], json!("badge_unavailable"));
    let rendered = value.to_string();
    assert!(!rendered.contains(SECRET), "secret leaked: {rendered}");
    assert!(
        !rendered.contains("invalid JSON"),
        "body parsed first: {rendered}"
    );
    assert_security_headers(&headers);
    stop(&mut server).await;
}

#[tokio::test]
async fn invalid_json_after_auth_is_400() {
    let (mock, _counter) = spawn_mock_badge().await;
    let (mut server, base) = start(seed_store(), test_config(mock)).await;
    let resp = reqwest::Client::new()
        .post(format!("{base}/api/docket/v1/ops/ticket-file"))
        .bearer_auth(SECRET)
        .header("content-type", "application/json")
        .body("not json{{")
        .send()
        .await;
    let resp = match resp {
        Ok(resp) => resp,
        Err(err) => panic!("request: {err}"),
    };
    let (status, value, headers) = json_body(resp, "invalid json").await;
    assert_eq!(status, 400, "value: {value}");
    assert_eq!(value["code"], json!("bad_request"));
    assert!(!value.to_string().contains(SECRET));
    assert_security_headers(&headers);
    stop(&mut server).await;
}

#[tokio::test]
async fn health_ops_and_host_refusal() {
    let (mock, _counter) = spawn_mock_badge().await;
    let (mut server, base) = start(seed_store(), test_config(mock)).await;
    let client = reqwest::Client::new();

    let resp = match client.get(format!("{base}/health")).send().await {
        Ok(resp) => resp,
        Err(err) => panic!("health request: {err}"),
    };
    let (status, value, headers) = json_body(resp, "health").await;
    assert_eq!(status, 200);
    assert_eq!(value, json!({"ok": true, "service": "docket"}));
    assert_security_headers(&headers);

    let resp = match client.get(format!("{base}/api/docket/v1/ops")).send().await {
        Ok(resp) => resp,
        Err(err) => panic!("ops request: {err}"),
    };
    let (status, value, headers) = json_body(resp, "ops").await;
    assert_eq!(status, 200);
    assert_security_headers(&headers);
    let ops = value["ops"].as_array();
    let ops = match ops {
        Some(ops) => ops,
        None => panic!("ops not array: {value}"),
    };
    assert!(!ops.is_empty());
    assert!(ops.iter().any(|op| op["name"] == json!("claim")
        && op["right"] == json!("claim")
        && op["summary"].as_str().is_some_and(|s| !s.is_empty())));
    assert!(ops.iter().all(|op| op.get("name").is_some()
        && op.get("right").is_some()
        && op.get("summary").is_some()));

    let resp = match client
        .get(format!("{base}/health"))
        .header("host", "evil.example.com")
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => panic!("host request: {err}"),
    };
    let (status, value, headers) = json_body(resp, "host refusal").await;
    assert_eq!(status, 403, "value: {value}");
    assert_security_headers(&headers);
    stop(&mut server).await;
}

#[tokio::test]
async fn stream_requires_bearer_and_read_right_and_supports_sse() {
    let (mock, _counter) = spawn_mock_badge().await;
    let (mut server, base) = start(seed_store(), test_config(mock)).await;
    let client = reqwest::Client::new();

    let resp = match client
        .get(format!("{base}/api/docket/v1/stream?after=0&limit=10"))
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => panic!("stream anon: {err}"),
    };
    let (status, value, headers) = json_body(resp, "stream anon").await;
    assert_eq!(status, 401);
    assert_eq!(value["code"], json!("unauthorized"));
    assert_security_headers(&headers);

    let resp = match client
        .get(format!("{base}/api/docket/v1/stream?after=0&limit=10"))
        .bearer_auth("no-read-secret-token")
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => panic!("stream no-read: {err}"),
    };
    let (status, value, headers) = json_body(resp, "stream no-read").await;
    assert_eq!(status, 403, "value: {value}");
    assert_eq!(value["code"], json!("door_closed"));
    assert_eq!(value["door"], json!("docket:read"));
    assert!(value["detail"].as_str().is_some_and(|d| d.contains("read")));
    assert!(!value.to_string().contains("no-read-secret-token"));
    assert_security_headers(&headers);

    let resp = match client
        .get(format!("{base}/api/docket/v1/stream?after=0&limit=10"))
        .bearer_auth("owner-secret-token")
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => panic!("stream owner: {err}"),
    };
    let (status, value, headers) = json_body(resp, "stream owner").await;
    assert_eq!(status, 200, "value: {value}");
    assert_security_headers(&headers);
    assert_eq!(value["next_seq"], json!(1));
    let events = value["events"].as_array();
    let events = match events {
        Some(events) => events,
        None => panic!("events not array: {value}"),
    };
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["ticket"], json!("AB-1"));

    let resp = match client
        .get(format!("{base}/api/docket/v1/stream?after=0&limit=10"))
        .bearer_auth("owner-secret-token")
        .header("accept", "text/event-stream")
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => panic!("stream sse: {err}"),
    };
    assert_eq!(resp.status().as_u16(), 200);
    assert_security_headers(resp.headers());
    let ctype = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(ctype.contains("text/event-stream"), "ctype: {ctype}");
    let text = match resp.text().await {
        Ok(text) => text,
        Err(err) => panic!("sse body: {err}"),
    };
    assert!(text.contains("AB-1"), "sse body: {text}");
    assert!(text.contains("data:"), "sse body: {text}");
    stop(&mut server).await;
}

#[tokio::test]
async fn claim_polls_badge_stream_before_dispatch() {
    let (mock, counter) = spawn_mock_badge().await;
    let store = seed_store();
    let (mut server, base) = start(store.clone(), test_config(mock)).await;
    let resp = reqwest::Client::new()
        .post(format!("{base}/api/docket/v1/ops/claim"))
        .bearer_auth(SECRET)
        .json(&json!({"ticket": "AB-1", "lease_ms": 60000}))
        .send()
        .await;
    let resp = match resp {
        Ok(resp) => resp,
        Err(err) => panic!("claim request: {err}"),
    };
    let (status, value, headers) = json_body(resp, "claim").await;
    assert_ne!(status, 503, "value: {value}");
    assert_ne!(status, 401, "value: {value}");
    assert!(!value.to_string().contains(SECRET), "leaked: {value}");
    assert_security_headers(&headers);
    assert!(
        counter.load(Ordering::SeqCst) >= 1,
        "badge stream not polled"
    );
    let watermark = ok(store.get_meta("badge_stream_seq"), "watermark");
    assert_eq!(watermark.as_deref(), Some("42"));
    stop(&mut server).await;
}

#[tokio::test]
async fn stream_never_leaks_in_house_events_to_visitor_or_scoped_reader() {
    let (mock, _counter) = spawn_mock_badge().await;
    let (mut server, base) = start(seed_visible_stream_store(), test_config(mock)).await;
    let client = reqwest::Client::new();
    let url = format!("{base}/api/docket/v1/stream?after=0&limit=10");

    for (token, visible, hidden) in [
        ("visitor-secret-token", "GST-1", "DOC-1"),
        ("doc-read-secret-token", "DOC-1", "GST-1"),
    ] {
        let resp = match client.get(&url).bearer_auth(token).send().await {
            Ok(resp) => resp,
            Err(err) => panic!("stream {token}: {err}"),
        };
        let (status, value, _headers) = json_body(resp, "filtered stream").await;
        assert_eq!(status, 200, "value: {value}");
        let events = match value["events"].as_array() {
            Some(events) => events,
            None => panic!("events not array: {value}"),
        };
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["ticket"], json!(visible));
        assert_eq!(value["next_seq"], json!(2));
        assert!(
            !value.to_string().contains(hidden),
            "unauthorized event leaked: {value}"
        );

        let resp = match client
            .get(&url)
            .bearer_auth(token)
            .header("accept", "text/event-stream")
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(err) => panic!("sse {token}: {err}"),
        };
        assert_eq!(resp.status().as_u16(), 200);
        let text = match resp.text().await {
            Ok(text) => text,
            Err(err) => panic!("sse body: {err}"),
        };
        assert!(text.contains(visible), "sse body: {text}");
        assert!(!text.contains(hidden), "unauthorized event in sse: {text}");
    }

    let resp = match client
        .get(&url)
        .bearer_auth("owner-secret-token")
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => panic!("owner stream: {err}"),
    };
    let (status, value, _headers) = json_body(resp, "owner stream").await;
    assert_eq!(status, 200, "value: {value}");
    assert_eq!(value["events"].as_array().map(Vec::len), Some(2));
    stop(&mut server).await;
}

#[tokio::test]
async fn failing_badge_stream_refuses_new_claims_but_allows_reads_releases() {
    let mock = spawn_mock_badge_failing_stream().await;
    let store = seed_store();
    let (mut server, base) = start(store.clone(), test_config(mock)).await;
    let client = reqwest::Client::new();

    let resp = match client
        .post(format!("{base}/api/docket/v1/ops/claim"))
        .bearer_auth(SECRET)
        .json(&json!({"id": "AB-1", "lease_ms": 60000}))
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => panic!("claim vs failing stream: {err}"),
    };
    let (status, value, _headers) = json_body(resp, "claim failing stream").await;
    assert_eq!(status, 503, "value: {value}");
    assert_eq!(value["code"], json!("badge_unavailable"));
    assert!(!value.to_string().contains(SECRET));
    assert_eq!(
        ok(
            store.get_meta(badge_stream::LAST_SYNC_META_KEY),
            "last sync"
        ),
        None
    );

    let resp = match client
        .post(format!("{base}/api/docket/v1/ops/ticket-show"))
        .bearer_auth(SECRET)
        .json(&json!({"id": "AB-1"}))
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => panic!("show vs failing stream: {err}"),
    };
    let (status, value, _headers) = json_body(resp, "show failing stream").await;
    assert_eq!(status, 200, "value: {value}");
    assert_eq!(value["id"], json!("AB-1"));
    assert_ne!(value["state"]["state"], json!("claimed"));

    // A release is a safe unblocking mutation and must still work while the
    // badge stream is down.
    let id = ok(TicketId::parse("AB-1"), "ticket id");
    let holder = ok(BadgeId::parse("badge-42"), "holder");
    ok(
        store.claim_ticket(&holder, &id, 600_000, None, 0, false, 1_700_000_000_000),
        "direct claim for release",
    );
    let resp = match client
        .post(format!("{base}/api/docket/v1/ops/release"))
        .bearer_auth(SECRET)
        .json(&json!({"id": "AB-1", "epoch": 1}))
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => panic!("release vs failing stream: {err}"),
    };
    let (status, value, _headers) = json_body(resp, "release failing stream").await;
    assert_eq!(status, 200, "value: {value}");
    assert_eq!(value["state"]["state"], json!("ready"));
    stop(&mut server).await;
}

#[tokio::test]
async fn stale_badge_stream_refuses_claim_even_when_poll_could_succeed() {
    let (mock, _counter) = spawn_mock_badge().await;
    let store = seed_store();
    let now = 1_700_000_000_000;
    let old = now - badge_stream::MAX_BADGE_STREAM_STALENESS_MS - 1;
    ok(
        badge_stream::record_successful_sync(store.as_ref(), old),
        "record stale sync",
    );
    let (mut server, base) = start(store.clone(), test_config(mock)).await;
    let client = reqwest::Client::new();
    let claim = json!({"id": "AB-1", "lease_ms": 60000});

    let resp = match client
        .post(format!("{base}/api/docket/v1/ops/claim"))
        .bearer_auth(SECRET)
        .json(&claim)
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => panic!("stale claim: {err}"),
    };
    let (status, value, _headers) = json_body(resp, "stale claim").await;
    assert_eq!(status, 503, "value: {value}");
    assert_eq!(value["code"], json!("badge_unavailable"));
    let shown = ok(store.get_ticket(&ok(TicketId::parse("AB-1"), "id")), "show");
    assert_ne!(shown.state.kind_name(), "claimed");

    // The refusal refreshes health best-effort, so the next claim can pass.
    let resp = match client
        .post(format!("{base}/api/docket/v1/ops/claim"))
        .bearer_auth(SECRET)
        .json(&claim)
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => panic!("recovered claim: {err}"),
    };
    let (status, value, _headers) = json_body(resp, "recovered claim").await;
    assert_eq!(status, 200, "value: {value}");
    assert_eq!(value["state"]["state"], json!("claimed"));
    stop(&mut server).await;
}

#[test]
fn error_json_maps_structured_fields_without_leaking_secret() {
    let door = error_json(
        &DocketError::DoorClosed {
            door: format!("docket:claim {SECRET}"),
            detail: "lacks right".to_owned(),
        },
        SECRET,
    );
    assert_eq!(door["code"], json!("door_closed"));
    assert_eq!(door["door"], json!("docket:claim [redacted]"));
    assert_eq!(door["detail"], json!("lacks right"));
    assert!(door["message"]
        .as_str()
        .is_some_and(|m| m.contains("door closed")));
    assert!(!door.to_string().contains(SECRET));

    let guest = error_json(
        &DocketError::GuestWall {
            audience: "in_house".to_owned(),
            badge: "visitor-1".to_owned(),
        },
        SECRET,
    );
    assert_eq!(guest["code"], json!("guest_wall"));
    assert_eq!(guest["audience"], json!("in_house"));
    assert_eq!(guest["badge"], json!("visitor-1"));

    let large = error_json(
        &DocketError::TooLarge {
            limit: 200,
            actual: 400,
        },
        SECRET,
    );
    assert_eq!(large["code"], json!("payload_too_large"));
    assert_eq!(large["limit"], json!(200));
    assert_eq!(large["actual"], json!(400));
    assert!(!large.to_string().contains(SECRET));
}

#[test]
fn host_allowlist_accepts_loopback_and_tailnet_only() {
    for host in [
        "127.0.0.1",
        "127.0.0.1:8080",
        "localhost:80",
        "[::1]:80",
        "machine.ts.net",
        "machine.ts.net:443",
        "100.64.1.2",
        "100.64.1.2:9000",
    ] {
        assert!(host_allowed(host), "{host} should be allowed");
    }
    for host in [
        "evil.example.com",
        "example.com:80",
        "100.64.1",
        "100.64.1.2.3",
        "127.0.0.2",
        "ts.net",
        "",
    ] {
        assert!(!host_allowed(host), "{host} should be refused");
    }
}
