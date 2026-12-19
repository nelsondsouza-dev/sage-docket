use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::badge_cache::{CheckCache, CHECK_CACHE_MAX_ENTRIES};
use crate::badge_client::BadgeClient;
use crate::badge_stream;
use crate::error::{DocketError, Result};
use crate::ops;
use crate::server::{spawn_server, ServerConfig};
use crate::store::tickets::FileTicketInput;
use crate::store::DocketStore;
use crate::types::{
    Audience, BadgeId, BadgeKind, Caller, DocketDoorGrant, DoorScope, Priority, ProjectKey, Ticket,
};

fn ok_or_panic<T>(res: Result<T>, ctx: &str) -> T {
    res.unwrap_or_else(|e| panic!("{ctx}: {e:?}"))
}

fn mk_proj(store: &DocketStore, key: &str, aud: Audience) -> ProjectKey {
    let pk = ok_or_panic(ProjectKey::parse(key), "proj");
    let slug = key.to_ascii_lowercase();
    ok_or_panic(
        store.create_project(pk.clone(), slug, key.into(), aud, 10),
        key,
    );
    pk
}

fn mk_ticket(store: &DocketStore, actor: &BadgeId, pk: ProjectKey, title: &str, at: i64) -> Ticket {
    let inp = FileTicketInput {
        project: pk,
        title: title.to_owned(),
        description: "shared work".into(),
        plan: String::new(),
        priority: Priority::Urgent,
        labels: Vec::new(),
        assignee: None,
        sprint: None,
        commit: true,
        blockers: Vec::new(),
    };
    ok_or_panic(store.file_ticket(actor, inp, at), title)
}

#[derive(Clone)]
struct MockState {
    hits: Arc<AtomicUsize>,
    malformed: Arc<AtomicBool>,
}

async fn mock_check(State(st): State<MockState>, hdrs: HeaderMap) -> (StatusCode, Json<Value>) {
    st.hits.fetch_add(1, Ordering::SeqCst);
    let raw = hdrs.get("authorization").and_then(|v| v.to_str().ok());
    let tok = raw.unwrap_or("").trim_start_matches("Bearer ");
    if tok == "tok-401" {
        let b = json!({"ok": false, "refusal": {"code": "session_not_live"}});
        return (StatusCode::UNAUTHORIZED, Json(b));
    }
    if st.malformed.swap(false, Ordering::SeqCst) {
        return (StatusCode::OK, Json(json!({"ok": true})));
    }
    let (id, handle, kind) = match tok {
        "tok-beta" => ("badge-beta", "bob", "member"),
        "tok-guest" => ("badge-guest", "guest", "visitor"),
        _ => ("badge-alpha", "alice", "member"),
    };
    let doors = json!([{"service": "docket", "scope": {"kind": "all"}, "right": "read"}]);
    let resp = json!({"badge": {"id": id, "handle": handle, "kind": kind}, "session": {"id": "s"}, "doors": doors});
    (StatusCode::OK, Json(resp))
}

async fn mock_stream() -> (StatusCode, Json<Value>) {
    let ev = json!({"seq": 5, "at": 1_000, "kind": "badge.suspended", "badge": "badge-alpha", "payload": {}});
    (StatusCode::OK, Json(json!({"events": [ev], "next_seq": 5})))
}

async fn spawn_mock_badge() -> (String, MockState) {
    let st = MockState {
        hits: Arc::new(AtomicUsize::new(0)),
        malformed: Arc::new(AtomicBool::new(false)),
    };
    let app = Router::new()
        .route("/api/badge/v1/check", post(mock_check))
        .route("/api/badge/v1/stream", get(mock_stream))
        .with_state(st.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|e| panic!("bind: {e}"));
    let addr = l.local_addr().unwrap_or_else(|e| panic!("addr: {e}"));
    tokio::spawn(async move {
        let _ = axum::serve(l, app).await;
    });
    (format!("http://{addr}"), st)
}

#[tokio::test]
async fn badge_client_cache_hit_ttl_and_invalidations() {
    let (url, st) = spawn_mock_badge().await;
    let client = BadgeClient::new(&url);
    let c1 = ok_or_panic(client.check("tok-alpha").await, "c1");
    let c2 = ok_or_panic(client.check("tok-alpha").await, "c2");
    assert_eq!(c1.badge, c2.badge);
    assert_eq!(st.hits.load(Ordering::SeqCst), 1);

    let fp_client = client.clone().with_fingerprint(json!({"client": "cli"}));
    let _ = ok_or_panic(fp_client.check("tok-alpha").await, "fp");
    let _ = ok_or_panic(client.check("tok-beta").await, "beta");
    assert_eq!(st.hits.load(Ordering::SeqCst), 3);

    client.invalidate_badge("badge-alpha");
    let _ = ok_or_panic(client.check("tok-beta").await, "beta cached");
    assert_eq!(st.hits.load(Ordering::SeqCst), 3);
    let _ = ok_or_panic(client.check("tok-alpha").await, "alpha evicted");
    assert_eq!(st.hits.load(Ordering::SeqCst), 4);

    client.invalidate_all();
    let _ = ok_or_panic(client.check("tok-beta").await, "beta cleared");
    assert_eq!(st.hits.load(Ordering::SeqCst), 5);

    let short = BadgeClient::new(&url).with_cache_ttl(Duration::from_millis(20));
    let _ = ok_or_panic(short.check("tok-alpha").await, "seed ttl");
    tokio::time::sleep(Duration::from_millis(30)).await;
    let _ = ok_or_panic(short.check("tok-alpha").await, "expired ttl");
    assert_eq!(st.hits.load(Ordering::SeqCst), 7);
}

#[tokio::test]
async fn badge_client_fail_closed_and_eviction_bounds() {
    let (url, st) = spawn_mock_badge().await;
    let client = BadgeClient::new(&url);
    let r1 = client.check("tok-401").await;
    let r2 = client.check("tok-401").await;
    assert!(matches!(r1, Err(DocketError::Unauthorized(_))));
    assert!(matches!(r2, Err(DocketError::Unauthorized(_))));
    assert_eq!(st.hits.load(Ordering::SeqCst), 2);

    st.malformed.store(true, Ordering::SeqCst);
    let bad = client.check("tok-alpha").await;
    assert!(matches!(bad, Err(DocketError::BadgeUnavailable(_))));
    let caller = ok_or_panic(client.check("tok-alpha").await, "recovered");
    assert_eq!(st.hits.load(Ordering::SeqCst), 4);

    let mut cache = CheckCache::default();
    let t0 = Instant::now();
    cache.set_ttl(Duration::from_millis(10));
    for i in 0..8 {
        let k = CheckCache::key(&url, None, &format!("e-{i}"));
        cache.insert(k, caller.clone(), t0);
    }
    cache.set_ttl(Duration::from_secs(30));
    let t1 = t0 + Duration::from_millis(20);
    for i in 8..CHECK_CACHE_MAX_ENTRIES {
        let k = CheckCache::key(&url, None, &format!("l-{i}"));
        cache.insert(k, caller.clone(), t1);
    }
    let k_live = CheckCache::key(&url, None, "l-8");
    cache.insert(CheckCache::key(&url, None, "prune"), caller.clone(), t1);
    assert!(cache.get(&k_live, t1).is_some());

    for i in 0..9 {
        let k = CheckCache::key(&url, None, &format!("f-{i}"));
        cache.insert(k, caller.clone(), t1);
    }
    cache.insert(CheckCache::key(&url, None, "full"), caller, t1);
    assert!(cache.get(&k_live, t1).is_none());
}

#[tokio::test]
async fn badge_stream_poll_once_invalidates_cached_badge() {
    let (url, st) = spawn_mock_badge().await;
    let client = BadgeClient::new(url);
    let store = ok_or_panic(DocketStore::open_in_memory(), "store");
    let actor = ok_or_panic(BadgeId::parse("system"), "actor");
    let _ = ok_or_panic(client.check("tok-alpha").await, "prime");
    let res = badge_stream::poll_once(&client, &store, &actor, "tok-alpha", 1_000).await;
    assert_eq!(ok_or_panic(res, "poll"), 0);
    let _ = ok_or_panic(client.check("tok-alpha").await, "recheck");
    assert_eq!(st.hits.load(Ordering::SeqCst), 2);
}

#[test]
fn schema_partial_indexes_and_needs_for_union_all() {
    let store = ok_or_panic(DocketStore::open_in_memory(), "store");
    {
        let conn = ok_or_panic(store.lock_conn(), "lock");
        let q = "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1";
        for idx in ["idx_tickets_review", "idx_tickets_claim_until"] {
            let cnt = conn
                .query_row(q, [idx], |r| r.get::<_, i64>(0))
                .unwrap_or(0);
            assert_eq!(cnt, 1);
        }
    }
    let proj = mk_proj(&store, "PR", Audience::InHouse);
    let alice = ok_or_panic(BadgeId::parse("alice"), "a");
    let bob = ok_or_panic(BadgeId::parse("bob"), "b");
    let t1 = mk_ticket(&store, &alice, proj.clone(), "Claimed", 20);
    ok_or_panic(
        store.claim_ticket(&alice, &t1.id, 60_000, None, 0, false, 30),
        "c1",
    );
    let t2 = mk_ticket(&store, &bob, proj.clone(), "Bob rev", 40);
    ok_or_panic(
        store.claim_ticket(&bob, &t2.id, 60_000, None, 0, false, 50),
        "c2",
    );
    ok_or_panic(store.submit_ticket(&bob, &t2.id, None, None, 60), "s2");
    let t3 = mk_ticket(&store, &alice, proj, "Alice rev", 70);
    ok_or_panic(
        store.claim_ticket(&alice, &t3.id, 60_000, None, 0, false, 80),
        "c3",
    );
    ok_or_panic(store.submit_ticket(&alice, &t3.id, None, None, 90), "s3");

    let needs = ok_or_panic(store.needs_for(&alice, 10), "needs");
    let ids: Vec<&str> = needs.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec![t1.id.as_str(), t2.id.as_str()]);
    assert_eq!(ok_or_panic(store.ticket_history(&t1.id, 10), "h1").len(), 2);
    assert_eq!(ok_or_panic(store.ticket_history(&t1.id, 10), "h2").len(), 2);
}

#[tokio::test]
async fn batched_visibility_and_stream_guest_wall() {
    let store = Arc::new(ok_or_panic(DocketStore::open_in_memory(), "store"));
    let pub_k = mk_proj(&store, "PU", Audience::Guest);
    let priv_k = mk_proj(&store, "PV", Audience::InHouse);
    let owner = ok_or_panic(BadgeId::parse("owner-1"), "owner");
    let p1 = mk_ticket(&store, &owner, pub_k.clone(), "Pub 1", 20);
    let _p2 = mk_ticket(&store, &owner, pub_k, "Pub 2", 30);
    let _h1 = mk_ticket(&store, &owner, priv_k, "Hidden", 40);
    ok_or_panic(
        store.claim_ticket(&owner, &p1.id, 60_000, None, 0, false, 50),
        "claim p1",
    );
    {
        let conn = ok_or_panic(store.lock_conn(), "lock");
        let sql = "PRAGMA foreign_keys = OFF;
            INSERT INTO events (ticket, at, actor, kind, payload_json) VALUES ('PU-999', 60, 'o', 'f', '{}');
            PRAGMA foreign_keys = ON;";
        conn.execute_batch(sql)
            .unwrap_or_else(|e| panic!("orphan: {e}"));
    }
    let grant = DocketDoorGrant {
        right: "read".into(),
        scope: DoorScope::All,
        max_live: None,
    };
    let guest = Caller {
        badge: ok_or_panic(BadgeId::parse("badge-guest"), "guest"),
        handle: "guest".into(),
        kind: BadgeKind::Visitor,
        session_id: "sg".into(),
        doors: vec![grant],
        current_stream_seq: 0,
    };
    let q = json!({"query": "shared"});
    let res = ok_or_panic(
        ops::dispatch(&store, &guest, "search", &q, None, 70),
        "search",
    );
    assert_eq!(res["tickets"].as_array().map(Vec::len).unwrap_or(0), 2);

    let (badge_url, _) = spawn_mock_badge().await;
    let cfg = ServerConfig {
        bind_addr: "127.0.0.1:0"
            .parse()
            .unwrap_or_else(|e| panic!("addr: {e}")),
        badge_client: BadgeClient::new(badge_url),
        stream_secret: None,
        clock: Arc::new(|| 1_700_000_000_000),
    };
    let mut srv = ok_or_panic(spawn_server(store, cfg).await, "spawn");
    let url = format!("http://{}/api/docket/v1/stream?after=0&limit=50", srv.addr);
    let req = reqwest::Client::new().get(url).bearer_auth("tok-guest");
    let resp = req.send().await.unwrap_or_else(|e| panic!("get: {e}"));
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value = resp.json().await.unwrap_or_else(|e| panic!("json: {e}"));
    assert_eq!(body["events"].as_array().map(Vec::len).unwrap_or(0), 3);
    assert_eq!(body["next_seq"].as_i64(), Some(5));
    srv.shutdown().await;
}
