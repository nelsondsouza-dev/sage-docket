use serde_json::{json, Value};
use tempfile::TempDir;

use super::*;
use crate::error::Result;
use crate::store::tickets::{FileTicketInput, ListFilter};
use crate::types::{
    Audience, BadgeId, BadgeKind, DocketDoorGrant, DoorScope, Priority, ProjectKey, RelationKind,
    Ticket, TicketState,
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

fn grant(right: &str, scope: DoorScope) -> DocketDoorGrant {
    DocketDoorGrant {
        right: right.to_owned(),
        scope,
        max_live: None,
    }
}

fn caller(kind: BadgeKind, id: &str, doors: Vec<DocketDoorGrant>) -> Caller {
    Caller {
        badge: ok(BadgeId::parse(id)),
        handle: id.to_owned(),
        kind,
        session_id: "s1".to_owned(),
        doors,
        current_stream_seq: 0,
    }
}

fn setup_project(store: &DocketStore, key: &str, audience: Audience) {
    let _ = ok(store.create_project(
        ok(ProjectKey::parse(key)),
        key.to_ascii_lowercase(),
        format!("Project {key}"),
        audience,
        100,
    ));
}

fn file_backlog(store: &DocketStore, key: &str, title: &str) -> Ticket {
    ok(store.file_ticket(
        &ok(BadgeId::parse("owner-1")),
        FileTicketInput {
            project: ok(ProjectKey::parse(key)),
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

#[test]
fn project_create_refuses_project_and_channel_scoped_administer() {
    let store = ok(DocketStore::open_in_memory());
    let project_admin = caller(
        BadgeKind::Member,
        "member-proj",
        vec![grant(
            "administer",
            DoorScope::Project {
                slug: "A".to_owned(),
            },
        )],
    );
    let channel_admin = caller(
        BadgeKind::Member,
        "member-chan",
        vec![grant(
            "administer",
            DoorScope::Channel {
                slug: "c".to_owned(),
            },
        )],
    );

    for (idx, actor) in [&project_admin, &channel_admin].into_iter().enumerate() {
        let key = format!("NEW{idx}");
        let err = err_of(dispatch(
            &store,
            actor,
            "project-create",
            &json!({ "key": key, "slug": format!("new{idx}"), "title": "Nope" }),
            None,
            200,
        ));
        assert_eq!(err.status_code(), 403);
        assert!(matches!(err, DocketError::DoorClosed { .. }), "{err:?}");
    }

    let global_admin = caller(
        BadgeKind::Member,
        "member-all",
        vec![grant("administer", DoorScope::All)],
    );
    let owner = caller(BadgeKind::Owner, "owner-1", Vec::new());
    let chief = caller(BadgeKind::Chief, "chief-1", Vec::new());
    for (idx, actor) in [&global_admin, &owner, &chief].into_iter().enumerate() {
        let key = format!("OK{idx}");
        let created = ok(dispatch(
            &store,
            actor,
            "project-create",
            &json!({ "key": key, "slug": format!("ok{idx}"), "title": "Allowed" }),
            None,
            200,
        ));
        assert_eq!(created["key"], key);
    }
}

fn setup_cross_project_parent(store: &DocketStore) -> (Ticket, Ticket) {
    setup_project(store, "PUB", Audience::Guest);
    setup_project(store, "PRIV", Audience::InHouse);
    let pub_ticket = file_backlog(store, "PUB", "public parent");
    let priv_ticket = file_backlog(store, "PRIV", "private child");
    ok(store.add_relation(
        &ok(BadgeId::parse("owner-1")),
        &priv_ticket.id,
        RelationKind::Parent,
        &pub_ticket.id,
        150,
    ));
    (pub_ticket, priv_ticket)
}

fn assert_both_backlog(store: &DocketStore, a: &Ticket, b: &Ticket) {
    assert!(matches!(
        ok(store.get_ticket(&a.id)).state,
        TicketState::Backlog { .. }
    ));
    assert!(matches!(
        ok(store.get_ticket(&b.id)).state,
        TicketState::Backlog { .. }
    ));
}

#[test]
fn promote_blocks_cross_project_guest_wall() {
    let store = ok(DocketStore::open_in_memory());
    let (pub_ticket, priv_ticket) = setup_cross_project_parent(&store);
    let visitor = caller(
        BadgeKind::Visitor,
        "visitor-1",
        vec![grant("decide", DoorScope::All)],
    );
    let err = err_of(dispatch(
        &store,
        &visitor,
        "promote",
        &json!({ "id": pub_ticket.id.as_str() }),
        None,
        200,
    ));
    assert_eq!(err.status_code(), 403);
    assert!(matches!(err, DocketError::GuestWall { .. }), "{err:?}");
    assert_both_backlog(&store, &pub_ticket, &priv_ticket);
}

#[test]
fn promote_blocks_missing_descendant_decide_and_allows_both() {
    let store = ok(DocketStore::open_in_memory());
    let (pub_ticket, priv_ticket) = setup_cross_project_parent(&store);
    let pub_only = caller(
        BadgeKind::Member,
        "member-pub",
        vec![grant(
            "decide",
            DoorScope::Project {
                slug: "PUB".to_owned(),
            },
        )],
    );
    let err = err_of(dispatch(
        &store,
        &pub_only,
        "promote",
        &json!({ "id": pub_ticket.id.as_str() }),
        None,
        201,
    ));
    assert_eq!(err.status_code(), 403);
    assert!(matches!(err, DocketError::DoorClosed { .. }), "{err:?}");
    assert_both_backlog(&store, &pub_ticket, &priv_ticket);

    let both = caller(
        BadgeKind::Member,
        "member-both",
        vec![
            grant("decide", DoorScope::Project { slug: "PUB".into() }),
            grant(
                "decide",
                DoorScope::Project {
                    slug: "PRIV".into(),
                },
            ),
        ],
    );
    let promoted = ok(dispatch(
        &store,
        &both,
        "promote",
        &json!({ "id": pub_ticket.id.as_str() }),
        None,
        202,
    ));
    assert_eq!(promoted["tickets"].as_array().map(Vec::len), Some(2));
    assert!(matches!(
        ok(store.get_ticket(&priv_ticket.id)).state,
        TicketState::Ready { .. }
    ));
}

#[test]
fn concurrent_dispatch_with_same_command_id_creates_one_ticket() {
    let dir = match TempDir::new() {
        Ok(dir) => dir,
        Err(err) => panic!("tempdir: {err}"),
    };
    let store = ok(DocketStore::open(&dir.path().join("docket.db")));
    setup_project(&store, "DOC", Audience::InHouse);
    let filer = caller(
        BadgeKind::Member,
        "member-1",
        vec![grant("file", DoorScope::All)],
    );
    let payload = json!({ "project": "DOC", "title": "concurrent once", "commit": false });
    let barrier = std::sync::Barrier::new(8);

    let results: Vec<Result<Value>> = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..8 {
            handles.push(scope.spawn(|| {
                barrier.wait();
                dispatch(
                    &store,
                    &filer,
                    "ticket-file",
                    &payload,
                    Some("cmd-concurrent-1"),
                    200,
                )
            }));
        }
        handles
            .into_iter()
            .map(|handle| match handle.join() {
                Ok(res) => res,
                Err(err) => panic!("worker thread panicked: {err:?}"),
            })
            .collect()
    });

    let first = ok(results
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("expected at least one result")));
    let tickets = ok(store.list_tickets(ListFilter {
        project: Some(ok(ProjectKey::parse("DOC"))),
        ..ListFilter::default()
    }));
    assert_eq!(tickets.len(), 1);
    assert_eq!(first["id"], tickets[0].id.as_str());
}
