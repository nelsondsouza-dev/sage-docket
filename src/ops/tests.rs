use serde_json::{json, Value};

use super::*;
use crate::error::Result;
use crate::store::tickets::{FileTicketInput, ListFilter};
use crate::types::{
    Audience, BadgeId, BadgeKind, DocketDoorGrant, DoorScope, Priority, ProjectKey, Ticket,
};

fn ok<T>(result: Result<T>) -> T {
    match result {
        Ok(value) => value,
        Err(err) => panic!("expected Ok, got {err:?}"),
    }
}

fn err_of<T>(result: Result<T>) -> DocketError {
    match result {
        Ok(_) => panic!("expected Err"),
        Err(err) => err,
    }
}

fn badge(raw: &str) -> BadgeId {
    ok(BadgeId::parse(raw))
}

fn pkey(raw: &str) -> ProjectKey {
    ok(ProjectKey::parse(raw))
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
        badge: badge(id),
        handle: id.to_owned(),
        kind,
        session_id: "s1".to_owned(),
        doors,
        current_stream_seq: 0,
    }
}

fn owner() -> Caller {
    caller(BadgeKind::Owner, "owner-1", Vec::new())
}

fn member(id: &str, rights: &[&str]) -> Caller {
    caller(
        BadgeKind::Member,
        id,
        rights
            .iter()
            .map(|right| grant(right, DoorScope::All))
            .collect(),
    )
}

fn scoped_member(id: &str, rights: &[&str], key: &str) -> Caller {
    caller(
        BadgeKind::Member,
        id,
        rights
            .iter()
            .map(|right| {
                grant(
                    right,
                    DoorScope::Project {
                        slug: key.to_owned(),
                    },
                )
            })
            .collect(),
    )
}

fn setup_project(store: &DocketStore, key: &str, audience: Audience) {
    let _ = ok(store.create_project(
        pkey(key),
        key.to_ascii_lowercase(),
        format!("Project {key}"),
        audience,
        100,
    ));
}

fn file_direct(store: &DocketStore, key: &str, title: &str) -> Ticket {
    ok(store.file_ticket(
        &badge("owner-1"),
        FileTicketInput {
            project: pkey(key),
            title: title.to_owned(),
            description: "details".to_owned(),
            plan: String::new(),
            priority: Priority::None,
            labels: Vec::new(),
            assignee: None,
            sprint: None,
            commit: false,
            blockers: Vec::new(),
        },
        100,
    ))
}

fn ticket_payload(id: &Ticket) -> Value {
    json!({ "id": id.id.as_str() })
}

#[test]
fn op_specs_serialize_and_count() {
    assert_eq!(OP_SPECS.len(), 34);
    let value = match serde_json::to_value(OP_SPECS) {
        Ok(value) => value,
        Err(err) => panic!("serialize OP_SPECS: {err}"),
    };
    match value.as_array() {
        Some(items) => assert_eq!(items.len(), 34),
        None => panic!("OP_SPECS should serialize as array"),
    }
    assert!(find_op("ticket-file").is_some());
    assert!(find_op("nope").is_none());
}

#[test]
fn door_closed_and_project_scoped_door() {
    let store = ok(DocketStore::open_in_memory());
    setup_project(&store, "DOC", Audience::InHouse);
    setup_project(&store, "ZZ", Audience::InHouse);
    let doc_ticket = file_direct(&store, "DOC", "doc ticket");
    let zz_ticket = file_direct(&store, "ZZ", "zz ticket");
    let doc_payload = ticket_payload(&doc_ticket);
    let zz_payload = ticket_payload(&zz_ticket);

    let plain = member("member-1", &[]);
    let err = err_of(dispatch(
        &store,
        &plain,
        "ticket-show",
        &doc_payload,
        None,
        200,
    ));
    assert!(matches!(err, DocketError::DoorClosed { .. }), "{err:?}");

    let scoped = caller(
        BadgeKind::Member,
        "member-2",
        vec![grant(
            "read",
            DoorScope::Project {
                slug: "DOC".to_owned(),
            },
        )],
    );
    let shown = ok(dispatch(
        &store,
        &scoped,
        "ticket-show",
        &doc_payload,
        None,
        200,
    ));
    assert_eq!(shown["id"], doc_ticket.id.as_str());
    let err = err_of(dispatch(
        &store,
        &scoped,
        "ticket-show",
        &zz_payload,
        None,
        200,
    ));
    assert!(matches!(err, DocketError::DoorClosed { .. }), "{err:?}");
}

#[test]
fn ticket_file_commit_requires_decide() {
    let store = ok(DocketStore::open_in_memory());
    setup_project(&store, "DOC", Audience::InHouse);
    let filer = member("member-1", &["file"]);
    let filed = ok(dispatch(
        &store,
        &filer,
        "ticket-file",
        &json!({ "project": "DOC", "title": "backlog one", "commit": false }),
        None,
        200,
    ));
    assert_eq!(filed["state"]["state"], "backlog");
    let err = err_of(dispatch(
        &store,
        &filer,
        "ticket-file",
        &json!({ "project": "DOC", "title": "ready one", "commit": true }),
        None,
        201,
    ));
    assert!(matches!(err, DocketError::DoorClosed { .. }), "{err:?}");

    let committer = member("member-2", &["file", "decide"]);
    let ready = ok(dispatch(
        &store,
        &committer,
        "ticket-file",
        &json!({ "project": "DOC", "title": "ready one", "commit": true }),
        None,
        202,
    ));
    assert_eq!(ready["state"]["state"], "ready");
}

#[test]
fn guest_wall_blocks_visitor_from_in_house() {
    let store = ok(DocketStore::open_in_memory());
    setup_project(&store, "DOC", Audience::InHouse);
    setup_project(&store, "GST", Audience::Guest);
    let doc_ticket = file_direct(&store, "DOC", "internal");
    let guest_ticket = file_direct(&store, "GST", "guest visible");
    let visitor = caller(
        BadgeKind::Visitor,
        "visitor-1",
        vec![
            grant("read", DoorScope::All),
            grant("administer", DoorScope::All),
        ],
    );

    let err = err_of(dispatch(
        &store,
        &visitor,
        "ticket-show",
        &ticket_payload(&doc_ticket),
        None,
        200,
    ));
    assert!(matches!(err, DocketError::GuestWall { .. }), "{err:?}");

    let shown = ok(dispatch(
        &store,
        &visitor,
        "ticket-show",
        &ticket_payload(&guest_ticket),
        None,
        200,
    ));
    assert_eq!(shown["id"], guest_ticket.id.as_str());

    let listed = ok(dispatch(
        &store,
        &visitor,
        "project-list",
        &json!({}),
        None,
        200,
    ));
    let keys: Vec<&str> = match listed["projects"].as_array() {
        Some(items) => items
            .iter()
            .filter_map(|item| item["key"].as_str())
            .collect(),
        None => panic!("projects should be an array"),
    };
    assert_eq!(keys, vec!["GST"]);

    let err = err_of(dispatch(
        &store,
        &visitor,
        "project-create",
        &json!({ "key": "NEW1", "slug": "new1", "title": "New", "audience": "in_house" }),
        None,
        200,
    ));
    assert!(matches!(err, DocketError::GuestWall { .. }), "{err:?}");
}

#[test]
fn link_requires_read_and_describe_on_both_projects() {
    let store = ok(DocketStore::open_in_memory());
    setup_project(&store, "DOC", Audience::InHouse);
    setup_project(&store, "ZZ", Audience::InHouse);
    let first = file_direct(&store, "DOC", "first");
    let second = file_direct(&store, "DOC", "second");
    let zz = file_direct(&store, "ZZ", "target");
    let linker = scoped_member("member-1", &["read", "describe"], "DOC");

    let linked = ok(dispatch(
        &store,
        &linker,
        "ticket-link",
        &json!({
            "from": first.id.as_str(),
            "kind": "related",
            "to": second.id.as_str(),
        }),
        None,
        200,
    ));
    assert_eq!(linked["from"], first.id.as_str());

    for (from, to) in [
        (first.id.as_str(), zz.id.as_str()),
        (zz.id.as_str(), first.id.as_str()),
    ] {
        let err = err_of(dispatch(
            &store,
            &linker,
            "ticket-link",
            &json!({ "from": from, "kind": "related", "to": to }),
            None,
            201,
        ));
        assert!(matches!(err, DocketError::DoorClosed { .. }), "{err:?}");
    }

    // Holding the mutating right on both projects without `read` on the
    // target must still fail closed.
    let no_read_target = caller(
        BadgeKind::Member,
        "member-2",
        vec![
            grant("read", DoorScope::Project { slug: "DOC".into() }),
            grant("describe", DoorScope::All),
        ],
    );
    let err = err_of(dispatch(
        &store,
        &no_read_target,
        "ticket-link",
        &json!({
            "from": first.id.as_str(),
            "kind": "related",
            "to": zz.id.as_str(),
        }),
        None,
        202,
    ));
    match err {
        DocketError::DoorClosed { door, .. } => assert_eq!(door, "docket:read"),
        other => panic!("expected read DoorClosed, got {other:?}"),
    }
}

#[test]
fn dep_add_requires_read_and_plan_on_both_projects() {
    let store = ok(DocketStore::open_in_memory());
    setup_project(&store, "DOC", Audience::InHouse);
    setup_project(&store, "ZZ", Audience::InHouse);
    let blocker = file_direct(&store, "DOC", "blocker");
    let blocked = file_direct(&store, "DOC", "blocked");
    let zz = file_direct(&store, "ZZ", "foreign");
    let planner = scoped_member("member-1", &["read", "plan"], "DOC");

    let dep = ok(dispatch(
        &store,
        &planner,
        "dep-add",
        &json!({ "blocker": blocker.id.as_str(), "blocked": blocked.id.as_str() }),
        None,
        200,
    ));
    assert_eq!(dep["blocker"], blocker.id.as_str());

    for (blocker_id, blocked_id) in [
        (blocker.id.as_str(), zz.id.as_str()),
        (zz.id.as_str(), blocked.id.as_str()),
    ] {
        let err = err_of(dispatch(
            &store,
            &planner,
            "dep-add",
            &json!({ "blocker": blocker_id, "blocked": blocked_id }),
            None,
            201,
        ));
        assert!(matches!(err, DocketError::DoorClosed { .. }), "{err:?}");
    }

    let no_read_target = caller(
        BadgeKind::Member,
        "member-2",
        vec![
            grant("read", DoorScope::Project { slug: "DOC".into() }),
            grant("plan", DoorScope::All),
        ],
    );
    let err = err_of(dispatch(
        &store,
        &no_read_target,
        "dep-add",
        &json!({ "blocker": zz.id.as_str(), "blocked": blocked.id.as_str() }),
        None,
        202,
    ));
    match err {
        DocketError::DoorClosed { door, .. } => assert_eq!(door, "docket:read"),
        other => panic!("expected read DoorClosed, got {other:?}"),
    }
}

#[test]
fn idempotent_replay_and_payload_conflict() {
    let store = ok(DocketStore::open_in_memory());
    setup_project(&store, "DOC", Audience::InHouse);
    let filer = member("member-1", &["file"]);
    let payload = json!({ "project": "DOC", "title": "once only", "commit": false });
    let first = ok(dispatch(
        &store,
        &filer,
        "ticket-file",
        &payload,
        Some("cmd-1"),
        200,
    ));
    let second = ok(dispatch(
        &store,
        &filer,
        "ticket-file",
        &payload,
        Some("cmd-1"),
        201,
    ));
    assert_eq!(first, second);
    let tickets = ok(store.list_tickets(ListFilter {
        project: Some(pkey("DOC")),
        ..ListFilter::default()
    }));
    assert_eq!(tickets.len(), 1);

    let err = err_of(dispatch(
        &store,
        &filer,
        "ticket-file",
        &json!({ "project": "DOC", "title": "different", "commit": false }),
        Some("cmd-1"),
        202,
    ));
    match err {
        DocketError::Conflict(message) => {
            assert_eq!(message, "command_id reused with different payload");
        }
        other => panic!("expected Conflict, got {other:?}"),
    }
}

#[test]
fn unreadable_blockers_look_identical_to_missing_ones() {
    let store = ok(DocketStore::open_in_memory());
    setup_project(&store, "AP", Audience::InHouse);
    setup_project(&store, "ZZ", Audience::InHouse);
    let hidden = file_direct(&store, "ZZ", "hidden blocker");
    let filer = scoped_member("member-1", &["file"], "AP");

    let invisible = err_of(dispatch(
        &store,
        &filer,
        "ticket-file",
        &json!({
            "project": "AP",
            "title": "blocked by an unseen ticket",
            "commit": false,
            "blockers": [hidden.id.as_str()],
        }),
        None,
        200,
    ));
    let unknown = err_of(dispatch(
        &store,
        &filer,
        "ticket-file",
        &json!({
            "project": "AP",
            "title": "blocked by nothing",
            "commit": false,
            "blockers": ["ZZ-99"],
        }),
        None,
        201,
    ));
    assert!(
        matches!(&invisible, DocketError::Validation(_)),
        "{invisible:?}"
    );
    assert_eq!(invisible.to_string(), unknown.to_string());
    assert_eq!(
        unknown.to_string(),
        "validation error: blocker ticket not found or not readable"
    );
    let written = ok(store.list_tickets(ListFilter {
        project: Some(pkey("AP")),
        ..ListFilter::default()
    }));
    assert!(written.is_empty(), "a refused file must write nothing");
}

#[test]
fn output_size_cap_rejects_large_lists() {
    let store = ok(DocketStore::open_in_memory());
    setup_project(&store, "DOC", Audience::InHouse);
    for index in 0..180 {
        let _ = file_direct(
            &store,
            "DOC",
            &format!("ticket number {index} with a long title"),
        );
    }
    let boss = owner();
    let err = err_of(dispatch(
        &store,
        &boss,
        "ticket-list",
        &json!({ "project": "DOC", "limit": 200 }),
        None,
        200,
    ));
    match err {
        DocketError::TooLarge { limit, actual } => {
            assert_eq!(limit, MAX_JSON_OUTPUT_BYTES);
            assert!(actual > limit, "{actual} <= {limit}");
        }
        other => panic!("expected TooLarge, got {other:?}"),
    }
}
