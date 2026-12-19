use axum::{
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};

use super::*;

async fn spawn(app: Router) -> String {
    let listener = match tokio::net::TcpListener::bind("127.0.0.1:0").await {
        Ok(l) => l,
        Err(e) => panic!("bind failed: {e}"),
    };
    let addr = match listener.local_addr() {
        Ok(a) => a,
        Err(e) => panic!("local_addr failed: {e}"),
    };
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

fn bearer(headers: &HeaderMap) -> String {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim_start_matches("Bearer ")
        .to_owned()
}

async fn check_handler(headers: HeaderMap, Json(_body): Json<Value>) -> (StatusCode, Json<Value>) {
    let token = bearer(&headers);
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
    let kinds = [
        "owner", "chief", "manager", "member", "session", "worker", "reviewer", "visitor",
    ];
    let kind = if kinds.contains(&token.as_str()) {
        token.as_str()
    } else {
        "member"
    };
    (
        StatusCode::OK,
        Json(json!({
            "badge": {"id": "badge-42", "handle": "alice", "kind": kind},
            "session": {"id": "sess-1"},
            "doors": [
                {"badge": "badge-42", "service": "docket", "scope": {"kind": "project", "slug": "alpha"}, "right": "claim", "max_live": 3},
                {"badge": "badge-42", "service": "docket", "scope": {"kind": "all"}, "right": "read", "max_live": null},
                {"badge": "badge-42", "service": "commons", "scope": {"kind": "all"}, "right": "claim", "max_live": 99},
                {"badge": "badge-42", "service": "docket", "scope": {"kind": "channel", "slug": "general"}, "right": "read", "max_live": 7}
            ]
        })),
    )
}

async fn stream_handler() -> (StatusCode, Json<Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "events": [
                {"seq": 11, "at": 111, "kind": "badge.suspended", "badge": "badge-42", "payload": {"reason": "x"}},
                {"seq": 12, "at": 222, "kind": "door.revoked", "badge": "badge-9", "payload": {"service": "docket", "right": "claim"}}
            ],
            "next_seq": 12
        })),
    )
}

async fn stream_envelope_handler() -> (StatusCode, Json<Value>) {
    (
        StatusCode::OK,
        Json(
            json!({"ok": true, "result": {"events": [{"seq": 42, "at": 1, "kind": "badge.retired", "badge": "badge-7", "payload": {}}], "next_seq": 42}}),
        ),
    )
}

fn the(v: &[DocketDoorGrant], i: usize) -> &DocketDoorGrant {
    match v.get(i) {
        Some(d) => d,
        None => panic!("missing door {i}"),
    }
}

#[tokio::test]
async fn check_filters_doors_and_parses_kinds() {
    let cases: [(&str, BadgeKind); 8] = [
        ("owner", BadgeKind::Owner),
        ("chief", BadgeKind::Chief),
        ("manager", BadgeKind::Manager),
        ("member", BadgeKind::Member),
        ("session", BadgeKind::Session),
        ("worker", BadgeKind::Worker),
        ("reviewer", BadgeKind::Reviewer),
        ("visitor", BadgeKind::Visitor),
    ];
    for (token, expected_kind) in cases {
        let base = spawn(Router::new().route("/api/badge/v1/check", post(check_handler))).await;
        let client = BadgeClient::new(base);
        let caller = match client.check(token).await {
            Ok(c) => c,
            Err(e) => panic!("check for {token} failed: {e}"),
        };
        assert_eq!(caller.kind, expected_kind);
        assert_eq!(caller.badge.as_str(), "badge-42");
        assert_eq!(caller.handle, "alice");
        assert_eq!(caller.session_id, "sess-1");
        assert_eq!(caller.current_stream_seq, 0);
        assert_eq!(caller.doors.len(), 3, "commons door must be filtered");
        let d0 = the(&caller.doors, 0);
        assert_eq!(d0.right, "claim");
        assert_eq!(
            d0.scope,
            DoorScope::Project {
                slug: "alpha".into()
            }
        );
        assert_eq!(d0.max_live, Some(3));
        let d1 = the(&caller.doors, 1);
        assert_eq!(d1.scope, DoorScope::All);
        assert_eq!(d1.max_live, None);
        let d2 = the(&caller.doors, 2);
        assert_eq!(
            d2.scope,
            DoorScope::Channel {
                slug: "general".into()
            }
        );
        assert_eq!(d2.max_live, Some(7));
    }
}

#[tokio::test]
async fn closed_port_fails_closed() {
    let port = match std::net::TcpListener::bind("127.0.0.1:0") {
        Ok(l) => {
            let p = l.local_addr().map(|a| a.port()).unwrap_or(0);
            drop(l);
            p
        }
        Err(e) => panic!("bind failed: {e}"),
    };
    let client = BadgeClient::new(format!("http://127.0.0.1:{port}"));
    match client.check("some-secret").await {
        Err(DocketError::BadgeUnavailable(_)) => {}
        other => panic!("expected BadgeUnavailable, got {other:?}"),
    }
}

#[tokio::test]
async fn refusal_maps_without_leaking_secret() {
    let base = spawn(Router::new().route("/api/badge/v1/check", post(check_handler))).await;
    let client = BadgeClient::new(base);
    match client.check("expired-secret-token").await {
        Err(DocketError::Unauthorized(msg)) => {
            assert!(!msg.contains("expired-secret-token"), "leaked: {msg}");
            assert!(msg.contains("session_not_live"), "msg: {msg}");
        }
        other => panic!("expected Unauthorized, got {other:?}"),
    }
    match client.check("forbidden-secret-token").await {
        Err(DocketError::Forbidden(msg)) => {
            assert!(!msg.contains("forbidden-secret-token"), "leaked: {msg}");
        }
        other => panic!("expected Forbidden, got {other:?}"),
    }
}

#[tokio::test]
async fn stream_parses_events_and_next_seq() {
    let base = spawn(Router::new().route("/api/badge/v1/stream", get(stream_handler))).await;
    let client = BadgeClient::new(base);
    let (events, next) = match client.stream("tok", 10, 200).await {
        Ok(v) => v,
        Err(e) => panic!("stream failed: {e}"),
    };
    assert_eq!(next, 12);
    assert_eq!(events.len(), 2);
    let second = match events.get(1) {
        Some(e) => e,
        None => panic!("missing second event"),
    };
    assert_eq!(second.seq, 12);
    assert_eq!(second.kind, "door.revoked");
    assert_eq!(second.badge.as_str(), "badge-9");
    assert_eq!(
        second.payload.get("service").and_then(Value::as_str),
        Some("docket")
    );
}

#[tokio::test]
async fn stream_supports_envelope_and_check_with_stream() {
    let base = spawn(
        Router::new()
            .route("/api/badge/v1/check", post(check_handler))
            .route("/api/badge/v1/stream", get(stream_handler)),
    )
    .await;
    let client = BadgeClient::new(base);
    let caller = match client.check_with_stream("member").await {
        Ok(c) => c,
        Err(e) => panic!("check_with_stream failed: {e}"),
    };
    assert_eq!(caller.current_stream_seq, 12);

    let base2 =
        spawn(Router::new().route("/api/badge/v1/stream", get(stream_envelope_handler))).await;
    let client2 = BadgeClient::new(base2);
    let (events, next) = match client2.stream("tok", 0, 10).await {
        Ok(v) => v,
        Err(e) => panic!("envelope stream failed: {e}"),
    };
    assert_eq!(next, 42);
    assert_eq!(events.len(), 1);
}
