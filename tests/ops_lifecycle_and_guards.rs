//! Real WAL-backed integration tests for `sage_docket::ops::dispatch` covering
//! project, sprint, ticket core, ticket flow, queries, guards, and payload validation.

use sage_docket::error::DocketError;
use sage_docket::ops::dispatch;
use sage_docket::store::DocketStore;
use sage_docket::types::{BadgeId, BadgeKind, Caller, DocketDoorGrant, DoorScope};
use serde_json::{json, Value};

fn open_wal_store() -> (tempfile::TempDir, DocketStore) {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = DocketStore::open(&dir.path().join("docket.sqlite3")).expect("open wal store");
    (dir, store)
}

fn grant(right: &str, scope: DoorScope) -> DocketDoorGrant {
    DocketDoorGrant {
        right: right.to_owned(),
        scope,
        max_live: None,
    }
}

fn caller(kind: BadgeKind, id: &str, doors: Vec<DocketDoorGrant>) -> Caller {
    Caller {
        badge: BadgeId::parse(id).expect("valid badge"),
        handle: id.to_owned(),
        kind,
        session_id: format!("sess-{id}"),
        doors,
        current_stream_seq: 1,
    }
}

fn all_global() -> Vec<DocketDoorGrant> {
    [
        "read",
        "file",
        "describe",
        "plan",
        "decide",
        "claim",
        "review",
        "administer",
    ]
    .into_iter()
    .map(|r| grant(r, DoorScope::All))
    .collect()
}

fn call(
    store: &DocketStore,
    who: &Caller,
    op: &str,
    payload: &Value,
    cid: Option<&str>,
    now: i64,
) -> Value {
    dispatch(store, who, op, payload, cid, now).expect("op should succeed")
}

fn call_err(
    store: &DocketStore,
    who: &Caller,
    op: &str,
    payload: &Value,
    cid: Option<&str>,
    now: i64,
) -> DocketError {
    dispatch(store, who, op, payload, cid, now).expect_err("op should fail")
}

#[test]
fn project_and_sprint_ops_cover_show_archive_drop_list_and_guest_wall() {
    let (_dir, store) = open_wal_store();
    let owner = caller(BadgeKind::Owner, "owner-1", all_global());
    let reader = caller(
        BadgeKind::Member,
        "reader-1",
        vec![grant(
            "read",
            DoorScope::Project {
                slug: "ALPHA".to_owned(),
            },
        )],
    );
    let visitor = caller(
        BadgeKind::Visitor,
        "visitor-1",
        vec![
            grant("read", DoorScope::All),
            grant("administer", DoorScope::All),
        ],
    );

    let alpha = call(
        &store,
        &owner,
        "project-create",
        &json!({ "key": "ALPHA", "slug": "alpha", "title": "Alpha" }),
        Some("cid-proj-1"),
        1_000,
    );
    assert_eq!(alpha["key"], "ALPHA");
    let guest = call(
        &store,
        &owner,
        "project-create",
        &json!({ "key": "GUEST", "slug": "guest", "title": "Guest", "audience": "guest" }),
        None,
        1_010,
    );
    assert_eq!(guest["audience"], "guest");
    assert!(matches!(
        call_err(
            &store,
            &visitor,
            "project-create",
            &json!({ "key": "PRIV", "slug": "priv", "title": "Priv", "audience": "in_house" }),
            None,
            1_020,
        ),
        DocketError::GuestWall { .. }
    ));

    let shown_key = call(
        &store,
        &reader,
        "project-show",
        &json!({ "key": "ALPHA" }),
        None,
        1_030,
    );
    assert_eq!(shown_key["slug"], "alpha");
    let shown_alias = call(
        &store,
        &reader,
        "project-show",
        &json!({ "project": "ALPHA" }),
        None,
        1_040,
    );
    assert_eq!(shown_alias["key"], "ALPHA");

    let all_active = call(
        &store,
        &owner,
        "project-list",
        &json!({ "life": "active" }),
        None,
        1_050,
    );
    assert_eq!(all_active["projects"].as_array().expect("arr").len(), 2);
    let visitor_list = call(&store, &visitor, "project-list", &json!({}), None, 1_060);
    assert_eq!(visitor_list["projects"].as_array().expect("arr").len(), 1);
    assert_eq!(visitor_list["projects"][0]["key"], "GUEST");

    assert!(matches!(
        call_err(
            &store,
            &reader,
            "project-archive",
            &json!({ "key": "ALPHA" }),
            None,
            1_070,
        ),
        DocketError::DoorClosed { .. }
    ));
    let archived = call(
        &store,
        &owner,
        "project-archive",
        &json!({ "key": "GUEST" }),
        None,
        1_080,
    );
    assert_eq!(archived["life"], "archived");

    assert!(matches!(
        call_err(
            &store,
            &reader,
            "sprint-plan",
            &json!({ "project": "ALPHA", "name": "s1" }),
            None,
            1_090,
        ),
        DocketError::DoorClosed { .. }
    ));
    assert!(matches!(
        call_err(
            &store,
            &owner,
            "sprint-show",
            &json!({ "project": "ALPHA" }),
            None,
            1_095,
        ),
        DocketError::BadRequest(_)
    ));

    let s1 = call(
        &store,
        &owner,
        "sprint-plan",
        &json!({ "project": "ALPHA", "name": "s1", "goal": "ship" }),
        None,
        1_100,
    );
    assert_eq!(s1["name"], "s1");
    let s2 = call(
        &store,
        &owner,
        "sprint-plan",
        &json!({ "project": "ALPHA", "sprint": "s2" }),
        None,
        1_110,
    );
    assert_eq!(s2["name"], "s2");
    let started = call(
        &store,
        &owner,
        "sprint-start",
        &json!({ "project": "ALPHA", "name": "s1" }),
        None,
        1_120,
    );
    assert_eq!(started["life"], "active");
    let sprint_list = call(
        &store,
        &reader,
        "sprint-list",
        &json!({ "project": "ALPHA" }),
        None,
        1_130,
    );
    assert_eq!(sprint_list["sprints"].as_array().expect("arr").len(), 2);
    let sprint_shown = call(
        &store,
        &reader,
        "sprint-show",
        &json!({ "project": "ALPHA", "sprint": "s1" }),
        None,
        1_140,
    );
    assert_eq!(sprint_shown["life"], "active");
    let closed = call(
        &store,
        &owner,
        "sprint-close",
        &json!({ "project": "ALPHA", "name": "s1" }),
        None,
        1_150,
    );
    assert_eq!(closed["life"], "closed");
    let dropped = call(
        &store,
        &owner,
        "sprint-drop",
        &json!({ "project": "ALPHA", "name": "s2" }),
        None,
        1_160,
    );
    assert_eq!(dropped["name"], "s2");
}

#[test]
fn ticket_core_ops_cover_describe_plan_decide_link_unlink_and_visibility() {
    let (_dir, store) = open_wal_store();
    let owner = caller(BadgeKind::Owner, "owner-1", all_global());
    let visitor = caller(
        BadgeKind::Visitor,
        "visitor-1",
        vec![grant("read", DoorScope::All)],
    );
    let filer_only = caller(
        BadgeKind::Member,
        "filer-1",
        vec![
            grant(
                "read",
                DoorScope::Project {
                    slug: "ALPHA".to_owned(),
                },
            ),
            grant(
                "file",
                DoorScope::Project {
                    slug: "ALPHA".to_owned(),
                },
            ),
        ],
    );

    call(
        &store,
        &owner,
        "project-create",
        &json!({ "key": "ALPHA", "slug": "alpha", "title": "Alpha" }),
        None,
        1_000,
    );
    call(
        &store,
        &owner,
        "project-create",
        &json!({ "key": "GUEST", "slug": "guest", "title": "Guest", "audience": "guest" }),
        None,
        1_010,
    );
    call(
        &store,
        &owner,
        "sprint-plan",
        &json!({ "project": "ALPHA", "name": "s1" }),
        None,
        1_020,
    );

    let t1 = call(
        &store,
        &owner,
        "ticket-file",
        &json!({
            "project": "ALPHA",
            "title": "Core ticket",
            "description": "initial",
            "plan": "step 1",
            "priority": 2,
            "labels": ["sec", "cov"],
            "assignee": "worker-1",
            "sprint": "s1",
            "commit": true
        }),
        None,
        1_100,
    );
    let t1_id = t1["id"].as_str().expect("id").to_owned();
    assert_eq!(t1["priority"], "High");

    let t2 = call(
        &store,
        &owner,
        "ticket-file",
        &json!({
            "project": "GUEST",
            "title": "Guest ticket",
            "priority": "urgent",
            "blockers": []
        }),
        None,
        1_110,
    );
    let t2_id = t2["id"].as_str().expect("id").to_owned();

    assert!(matches!(
        call_err(
            &store,
            &filer_only,
            "ticket-file",
            &json!({ "project": "ALPHA", "title": "Unreadable blocker", "blockers": [t2_id] }),
            None,
            1_120,
        ),
        DocketError::Validation(_)
    ));
    assert!(matches!(
        call_err(
            &store,
            &filer_only,
            "ticket-file",
            &json!({ "project": "ALPHA", "title": "Needs decide", "commit": true }),
            None,
            1_130,
        ),
        DocketError::DoorClosed { .. }
    ));

    let shown = call(
        &store,
        &owner,
        "ticket-show",
        &json!({ "id": t1_id }),
        None,
        1_140,
    );
    assert_eq!(shown["id"], t1_id);
    let proj_list = call(
        &store,
        &owner,
        "ticket-list",
        &json!({ "project": "ALPHA" }),
        None,
        1_150,
    );
    assert_eq!(proj_list["tickets"].as_array().expect("arr").len(), 1);
    let global_owner = call(&store, &owner, "ticket-list", &json!({}), None, 1_160);
    assert_eq!(global_owner["tickets"].as_array().expect("arr").len(), 2);
    let global_visitor = call(&store, &visitor, "ticket-list", &json!({}), None, 1_170);
    assert_eq!(global_visitor["tickets"].as_array().expect("arr").len(), 1);
    assert_eq!(global_visitor["tickets"][0]["id"], t2_id);

    let described = call(
        &store,
        &owner,
        "ticket-describe",
        &json!({
            "id": t1_id,
            "title": "Updated core ticket",
            "description": "updated",
            "labels": ["core"]
        }),
        None,
        1_180,
    );
    assert_eq!(described["title"], "Updated core ticket");
    let planned_clear = call(
        &store,
        &owner,
        "ticket-plan",
        &json!({ "id": t1_id, "plan": "revised", "priority": "medium", "sprint": null }),
        None,
        1_190,
    );
    assert!(planned_clear["sprint"].is_null());
    let planned_set = call(
        &store,
        &owner,
        "ticket-plan",
        &json!({ "id": t1_id, "sprint": "s1" }),
        None,
        1_200,
    );
    assert_eq!(planned_set["sprint"], "ALPHA-s1");

    let decided_clear = call(
        &store,
        &owner,
        "ticket-decide",
        &json!({ "id": t1_id, "assignee": null }),
        None,
        1_210,
    );
    assert!(decided_clear["assignee"].is_null());
    let decided_set = call(
        &store,
        &owner,
        "ticket-decide",
        &json!({ "id": t1_id, "assignee": "worker-2" }),
        None,
        1_220,
    );
    assert_eq!(decided_set["assignee"], "worker-2");

    let linked = call(
        &store,
        &owner,
        "ticket-link",
        &json!({ "from_id": t1_id, "kind": "related", "to_id": t2_id }),
        None,
        1_230,
    );
    assert_eq!(linked["kind"], "related");
    assert!(matches!(
        call_err(
            &store,
            &visitor,
            "ticket-link",
            &json!({ "from": t1_id, "kind": "related", "to": t2_id }),
            None,
            1_240,
        ),
        DocketError::GuestWall { .. }
    ));
    let unlinked = call(
        &store,
        &owner,
        "ticket-unlink",
        &json!({ "from": t1_id, "kind": "related", "to": t2_id }),
        None,
        1_250,
    );
    assert_eq!(unlinked["removed"], true);

    let history = call(
        &store,
        &owner,
        "ticket-history",
        &json!({ "id": t1_id, "limit": 20 }),
        None,
        1_260,
    );
    assert!(history["events"].as_array().expect("arr").len() >= 3);
}

#[test]
fn ticket_flow_ops_cover_promote_shelve_cancel_claim_renew_release_submit_status_build_review() {
    let (_dir, store) = open_wal_store();
    let owner = caller(BadgeKind::Owner, "owner-1", all_global());
    let worker = caller(BadgeKind::Member, "worker-1", all_global());
    let reviewer = caller(BadgeKind::Member, "reviewer-1", all_global());

    call(
        &store,
        &owner,
        "project-create",
        &json!({ "key": "FLOW", "slug": "flow", "title": "Flow" }),
        None,
        1_000,
    );
    let blocker = call(
        &store,
        &owner,
        "ticket-file",
        &json!({ "project": "FLOW", "title": "Blocker" }),
        None,
        1_010,
    );
    let blocker_id = blocker["id"].as_str().expect("id").to_owned();
    let main_t = call(
        &store,
        &owner,
        "ticket-file",
        &json!({ "project": "FLOW", "title": "Main" }),
        None,
        1_020,
    );
    let main_id = main_t["id"].as_str().expect("id").to_owned();

    let dep = call(
        &store,
        &owner,
        "dep-add",
        &json!({ "blocker_id": blocker_id, "blocked_id": main_id }),
        None,
        1_030,
    );
    assert_eq!(dep["blocker"], blocker_id);

    let promoted = call(
        &store,
        &owner,
        "promote",
        &json!({ "id": blocker_id }),
        None,
        1_040,
    );
    assert_eq!(promoted["id"], blocker_id);
    assert!(promoted["tickets"].as_array().is_some());

    let shelved = call(
        &store,
        &owner,
        "shelve",
        &json!({ "id": blocker_id }),
        None,
        1_050,
    );
    assert_eq!(shelved["state"]["state"], "backlog");

    let cancelled = call(
        &store,
        &owner,
        "cancel",
        &json!({ "id": main_id, "reason": "superseded" }),
        None,
        1_060,
    );
    assert_eq!(cancelled["state"]["state"], "cancelled");

    call(
        &store,
        &owner,
        "promote",
        &json!({ "id": blocker_id }),
        None,
        1_070,
    );
    let claimed = call(
        &store,
        &worker,
        "claim",
        &json!({ "id": blocker_id, "lease_ms": "120000" }),
        None,
        1_080,
    );
    let epoch = claimed["state"]["epoch"].as_u64().expect("epoch");
    let renewed = call(
        &store,
        &worker,
        "renew",
        &json!({ "id": blocker_id, "epoch": epoch.to_string(), "lease_ms": 180_000 }),
        None,
        1_090,
    );
    assert_eq!(renewed["state"]["state"], "claimed");

    let released = call(
        &store,
        &worker,
        "release",
        &json!({ "id": blocker_id, "epoch": epoch }),
        None,
        1_100,
    );
    assert_eq!(released["state"]["state"], "ready");

    let claimed2 = call(
        &store,
        &worker,
        "claim",
        &json!({ "id": blocker_id }),
        None,
        1_110,
    );
    let epoch2 = claimed2["state"]["epoch"].as_u64().expect("epoch2");
    let status = call(
        &store,
        &worker,
        "ticket-status",
        &json!({ "id": blocker_id, "note": "halfway" }),
        None,
        1_120,
    );
    assert_eq!(status["id"], blocker_id);
    assert_eq!(status["note"], "halfway");

    let linked_build = call(
        &store,
        &worker,
        "build-link",
        &json!({ "id": blocker_id, "build_id": "bld-1" }),
        None,
        1_130,
    );
    assert_eq!(linked_build["build_id"], "bld-1");

    let submitted = call(
        &store,
        &worker,
        "submit",
        &json!({ "id": blocker_id, "epoch": epoch2, "build": "bld-2" }),
        None,
        1_140,
    );
    assert_eq!(submitted["state"]["state"], "review");

    let sent_back = call(
        &store,
        &reviewer,
        "send-back",
        &json!({ "id": blocker_id, "reason": "add test" }),
        None,
        1_150,
    );
    assert_eq!(sent_back["state"]["state"], "ready");

    let claimed3 = call(
        &store,
        &worker,
        "claim",
        &json!({ "id": blocker_id }),
        None,
        1_160,
    );
    let epoch3 = claimed3["state"]["epoch"].as_u64().expect("epoch3");
    call(
        &store,
        &worker,
        "submit",
        &json!({ "id": blocker_id, "epoch": epoch3, "build_id": "bld-3" }),
        None,
        1_170,
    );
    let accepted = call(
        &store,
        &reviewer,
        "accept",
        &json!({ "id": blocker_id }),
        None,
        1_180,
    );
    assert_eq!(accepted["state"]["state"], "done");
}

#[test]
fn queries_and_payload_validation_cover_queue_needs_search_and_bad_types() {
    let (_dir, store) = open_wal_store();
    let owner = caller(BadgeKind::Owner, "owner-1", all_global());
    let visitor = caller(
        BadgeKind::Visitor,
        "visitor-1",
        vec![grant("read", DoorScope::All)],
    );

    call(
        &store,
        &owner,
        "project-create",
        &json!({ "key": "QRY", "slug": "qry", "title": "Query" }),
        None,
        1_000,
    );
    call(
        &store,
        &owner,
        "project-create",
        &json!({ "key": "PUB", "slug": "pub", "title": "Public", "audience": "guest" }),
        None,
        1_010,
    );
    let first = call(
        &store,
        &owner,
        "ticket-file",
        &json!({
            "project": "QRY",
            "title": "needle one",
            "assignee": "owner-1",
            "commit": true
        }),
        Some("cid-file-1"),
        1_020,
    );
    let replay = call(
        &store,
        &owner,
        "ticket-file",
        &json!({
            "project": "QRY",
            "title": "needle one",
            "assignee": "owner-1",
            "commit": true
        }),
        Some("cid-file-1"),
        1_025,
    );
    assert_eq!(first["id"], replay["id"]);
    assert!(matches!(
        call_err(
            &store,
            &owner,
            "ticket-file",
            &json!({ "project": "QRY", "title": "different" }),
            Some("cid-file-1"),
            1_026,
        ),
        DocketError::Conflict(_)
    ));
    call(
        &store,
        &owner,
        "ticket-file",
        &json!({ "project": "QRY", "title": "needle two", "commit": true }),
        None,
        1_030,
    );
    call(
        &store,
        &owner,
        "ticket-file",
        &json!({ "project": "PUB", "title": "needle pub", "commit": true }),
        None,
        1_040,
    );

    let queue = call(
        &store,
        &owner,
        "queue",
        &json!({ "project": "QRY", "assignee": "owner-1", "limit": 10 }),
        None,
        1_050,
    );
    let q_titles: Vec<&str> = queue["tickets"]
        .as_array()
        .expect("arr")
        .iter()
        .filter_map(|t| t["title"].as_str())
        .collect();
    assert_eq!(q_titles.len(), 2);
    assert!(q_titles.contains(&"needle one"));
    assert!(q_titles.contains(&"needle two"));
    call(
        &store,
        &owner,
        "claim",
        &json!({ "id": first["id"] }),
        None,
        1_055,
    );
    let needs = call(
        &store,
        &owner,
        "needs",
        &json!({ "limit": 10 }),
        None,
        1_060,
    );
    assert!(!needs["tickets"].as_array().expect("arr").is_empty());

    let search_proj = call(
        &store,
        &owner,
        "search",
        &json!({ "query": "needle", "project": "QRY", "limit": 10 }),
        None,
        1_070,
    );
    assert_eq!(search_proj["tickets"].as_array().expect("arr").len(), 2);
    let search_owner = call(
        &store,
        &owner,
        "search",
        &json!({ "query": "needle" }),
        None,
        1_080,
    );
    assert_eq!(search_owner["tickets"].as_array().expect("arr").len(), 3);
    let search_visitor = call(
        &store,
        &visitor,
        "search",
        &json!({ "query": "needle" }),
        None,
        1_090,
    );
    assert_eq!(search_visitor["tickets"].as_array().expect("arr").len(), 1);

    let first_id = first["id"].as_str().expect("id").to_owned();
    let shown_alias = call(
        &store,
        &owner,
        "ticket-show",
        &json!({ "ticket_id": first_id }),
        None,
        1_100,
    );
    assert_eq!(shown_alias["id"], first_id);

    let bad_cases = [
        ("not-an-op", json!({})),
        ("ticket-file", json!({ "project": 123, "title": "bad" })),
        ("ticket-file", json!({ "project": "QRY", "title": 42 })),
        (
            "ticket-file",
            json!({ "project": "QRY", "title": "t", "description": 42 }),
        ),
        (
            "ticket-file",
            json!({ "project": "QRY", "title": "t", "commit": "yes" }),
        ),
        (
            "ticket-file",
            json!({ "project": "QRY", "title": "t", "priority": -1 }),
        ),
        (
            "ticket-file",
            json!({ "project": "QRY", "title": "t", "priority": 999 }),
        ),
        (
            "ticket-file",
            json!({ "project": "QRY", "title": "t", "priority": true }),
        ),
        (
            "ticket-file",
            json!({ "project": "QRY", "title": "t", "labels": [1] }),
        ),
        (
            "ticket-describe",
            json!({ "id": first_id, "labels": "not-array" }),
        ),
        ("ticket-plan", json!({ "id": first_id, "sprint": 9 })),
        ("ticket-history", json!({ "id": first_id, "limit": -5 })),
        ("ticket-history", json!({ "id": first_id, "limit": "abc" })),
        ("claim", json!({ "id": first_id, "lease_ms": "nope" })),
        ("claim", json!({ "id": first_id, "lease_ms": true })),
        ("renew", json!({ "id": first_id, "epoch": true })),
        ("renew", json!({ "id": first_id, "epoch": "bad" })),
    ];
    for (op, payload) in bad_cases {
        let err = call_err(&store, &owner, op, &payload, None, 1_200);
        assert!(
            matches!(
                err,
                DocketError::BadRequest(_) | DocketError::NotFound(_) | DocketError::Validation(_)
            ),
            "unexpected error for {op} {payload}: {err:?}"
        );
    }
}
