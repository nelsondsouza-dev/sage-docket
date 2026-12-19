use rusqlite::params;

use crate::types::RelationKind;

use super::*;

fn ok<T>(result: Result<T>) -> T {
    match result {
        Ok(value) => value,
        Err(err) => panic!("unexpected error: {err}"),
    }
}

fn badge(raw: &str) -> BadgeId {
    ok(BadgeId::parse(raw))
}

fn pkey(raw: &str) -> ProjectKey {
    ok(ProjectKey::parse(raw))
}

fn ticket_id(raw: &str) -> TicketId {
    ok(TicketId::parse(raw))
}

fn insert_project(store: &DocketStore, key: &str, life: &str) {
    let guard = ok(lock_conn(store));
    ok(guard
        .execute(
            "INSERT INTO projects (key, slug, title, audience, life, next_seq, created_at, updated_at) \
             VALUES (?1, ?2, ?3, 'in_house', ?4, 1, 0, 0)",
            params![key, key.to_ascii_lowercase(), format!("Project {key}"), life],
        )
        .map_err(DocketError::from));
}

fn setup() -> DocketStore {
    let store = ok(DocketStore::open_in_memory());
    insert_project(&store, "AP", "active");
    insert_project(&store, "ZZ", "active");
    insert_project(&store, "AR", "archived");
    store
}

fn base_input(project: &str, title: &str, commit: bool) -> FileTicketInput {
    FileTicketInput {
        project: pkey(project),
        title: title.to_owned(),
        description: "details".to_owned(),
        plan: "do it".to_owned(),
        priority: Priority::Medium,
        labels: vec!["core".to_owned()],
        assignee: None,
        sprint: None,
        commit,
        blockers: Vec::new(),
    }
}

fn file(store: &DocketStore, actor: &BadgeId, input: FileTicketInput) -> Ticket {
    ok(store.file_ticket(actor, input, 1_000))
}

fn claim(store: &DocketStore, actor: &BadgeId, id: &TicketId, now: i64, stream_seq: i64) -> Ticket {
    ok(store.claim_ticket(actor, id, 60_000, None, stream_seq, false, now))
}

fn drive_to_done(
    store: &DocketStore,
    id: &TicketId,
    submitter: &BadgeId,
    reviewer: &BadgeId,
    now: i64,
) -> Ticket {
    claim(store, submitter, id, now, 1);
    ok(store.submit_ticket(submitter, id, None, None, now));
    ok(store.accept_ticket(reviewer, id, false, now))
}

fn ready_ticket(store: &DocketStore, actor: &BadgeId, title: &str) -> Ticket {
    file(store, actor, base_input("AP", title, true))
}

#[test]
fn file_backlog_normalizes_labels_and_sequences() {
    let store = setup();
    let actor = badge("alice");
    let mut input = base_input("AP", "First ticket", false);
    input.labels = vec![" Beta ".to_owned(), "alpha".to_owned(), "BETA".to_owned()];
    let first = file(&store, &actor, input);
    assert_eq!(first.id, ticket_id("AP-1"));
    assert_eq!(first.seq, 1);
    assert_eq!(first.labels, vec!["alpha".to_owned(), "beta".to_owned()]);
    assert!(matches!(
        first.state,
        TicketState::Backlog { last_epoch: 0 }
    ));

    let second = file(&store, &actor, base_input("AP", "Second", false));
    assert_eq!(second.id, ticket_id("AP-2"));

    let other = file(&store, &actor, base_input("ZZ", "Other project", false));
    assert_eq!(other.id, ticket_id("ZZ-1"));
}

#[test]
fn file_ready_blocked_and_done_blockers() {
    let store = setup();
    let actor = badge("alice");
    let reviewer = badge("reviewer");

    let ready = ready_ticket(&store, &actor, "Ready one");
    assert!(matches!(ready.state, TicketState::Ready { last_epoch: 0 }));

    let blocker_one = ready_ticket(&store, &actor, "Blocker one");
    let blocker_two = ready_ticket(&store, &actor, "Blocker two");
    drive_to_done(&store, &blocker_two.id, &actor, &reviewer, 1_000);

    let mut input = base_input("AP", "Blocked one", true);
    input.blockers = vec![blocker_one.id.clone(), blocker_two.id.clone()];
    let blocked = file(&store, &actor, input);
    assert_eq!(
        blocked.state,
        TicketState::Blocked {
            waiting: 1,
            last_epoch: 0
        }
    );

    let mut backlog_input = base_input("AP", "Still backlog", false);
    backlog_input.blockers = vec![blocker_one.id.clone()];
    let backlog = file(&store, &actor, backlog_input);
    assert!(matches!(backlog.state, TicketState::Backlog { .. }));
}

#[test]
fn file_validation_project_and_sprint_errors() {
    let store = setup();
    let actor = badge("alice");

    let empty = store.file_ticket(&actor, base_input("AP", "   ", false), 1_000);
    assert!(matches!(empty, Err(DocketError::Validation(_))));

    let mut big = base_input("AP", "Big description", false);
    big.description = "x".repeat(16_385);
    let big_err = store.file_ticket(&actor, big, 1_000);
    assert!(matches!(big_err, Err(DocketError::TooLarge { .. })));

    let missing = store.file_ticket(&actor, base_input("QQ", "No project", false), 1_000);
    assert!(matches!(missing, Err(DocketError::NotFound(_))));

    let archived = store.file_ticket(&actor, base_input("AR", "Archived", false), 1_000);
    assert!(matches!(archived, Err(DocketError::Conflict(_))));

    let mut missing_blocker = base_input("AP", "Missing blocker", true);
    missing_blocker.blockers = vec![ticket_id("AP-99")];
    let blocker_err = store.file_ticket(&actor, missing_blocker, 1_000);
    assert!(matches!(blocker_err, Err(DocketError::NotFound(_))));

    let mut missing_sprint = base_input("AP", "Missing sprint", false);
    missing_sprint.sprint = Some("AP-nope".to_owned());
    let sprint_err = store.file_ticket(&actor, missing_sprint, 1_000);
    assert!(matches!(sprint_err, Err(DocketError::NotFound(_))));
}

#[test]
fn get_list_filters_and_pagination() {
    let store = setup();
    let actor = badge("alice");
    let bob = badge("bob");
    let first = ready_ticket(&store, &actor, "Alpha work");
    let mut second_input = base_input("AP", "Beta work", false);
    second_input.labels = vec!["urgent-label".to_owned()];
    second_input.assignee = Some(bob.clone());
    let second = file(&store, &actor, second_input);
    claim(&store, &bob, &first.id, 1_000, 5);

    let list = ok(store.list_tickets(ListFilter {
        project: Some(pkey("AP")),
        ..ListFilter::default()
    }));
    assert_eq!(list.len(), 2);

    let ready = ok(store.list_tickets(ListFilter {
        state: Some("backlog".to_owned()),
        ..ListFilter::default()
    }));
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[0].id, second.id);

    let by_label = ok(store.list_tickets(ListFilter {
        label: Some("Urgent-Label".to_owned()),
        ..ListFilter::default()
    }));
    assert_eq!(by_label.len(), 1);
    assert_eq!(by_label[0].id, second.id);

    let by_holder = ok(store.list_tickets(ListFilter {
        holder: Some(bob.clone()),
        ..ListFilter::default()
    }));
    assert_eq!(by_holder.len(), 1);
    assert_eq!(by_holder[0].id, first.id);

    let page = ok(store.list_tickets(ListFilter {
        limit: Some(1),
        offset: Some(1),
        ..ListFilter::default()
    }));
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].id, second.id);

    assert!(matches!(
        store.get_ticket(&ticket_id("AP-42")),
        Err(DocketError::NotFound(_))
    ));
}

#[test]
fn describe_plan_decide_and_terminal_guards() {
    let store = setup();
    let actor = badge("alice");
    let bob = badge("bob");
    let reviewer = badge("reviewer");
    let ticket = ready_ticket(&store, &actor, "Original");

    let described = ok(store.describe_ticket(
        &actor,
        &ticket.id,
        Some("Renamed".to_owned()),
        Some("new details".to_owned()),
        Some(vec![" Zulu ".to_owned(), "alpha".to_owned()]),
        2_000,
    ));
    assert_eq!(described.title, "Renamed");
    assert_eq!(described.description, "new details");
    assert_eq!(
        described.labels,
        vec!["alpha".to_owned(), "zulu".to_owned()]
    );

    let sprint = ok(store.plan_sprint(&pkey("AP"), "S1".to_owned(), "goal".to_owned(), 1_500));
    let planned = ok(store.plan_ticket(
        &actor,
        &ticket.id,
        Some("step by step".to_owned()),
        Some(Priority::Urgent),
        Some(Some(sprint.id.clone())),
        2_100,
    ));
    assert_eq!(planned.plan, "step by step");
    assert_eq!(planned.priority, Priority::Urgent);
    assert_eq!(planned.sprint.as_deref(), Some(sprint.id.as_str()));

    let decided = ok(store.decide_ticket(&actor, &ticket.id, Some(Some(bob.clone())), 2_200));
    assert_eq!(decided.assignee, Some(bob.clone()));
    let cleared = ok(store.decide_ticket(&actor, &ticket.id, Some(None), 2_300));
    assert_eq!(cleared.assignee, None);

    drive_to_done(&store, &ticket.id, &actor, &reviewer, 3_000);
    assert!(matches!(
        store.describe_ticket(
            &actor,
            &ticket.id,
            Some("Nope".to_owned()),
            None,
            None,
            4_000
        ),
        Err(DocketError::Conflict(_))
    ));
    assert!(matches!(
        store.plan_ticket(
            &actor,
            &ticket.id,
            Some("nope".to_owned()),
            None,
            None,
            4_000
        ),
        Err(DocketError::Conflict(_))
    ));
}

#[test]
fn plan_ticket_rejects_closed_sprint() {
    let store = setup();
    let actor = badge("alice");
    let ticket = ready_ticket(&store, &actor, "Plan target");
    let sprint = ok(store.plan_sprint(&pkey("AP"), "S1".to_owned(), "goal".to_owned(), 1_000));
    ok(store.start_sprint(&pkey("AP"), "S1", 1_100));
    ok(store.close_sprint(&actor, &pkey("AP"), "S1", 1_200));
    assert!(matches!(
        store.plan_ticket(
            &actor,
            &ticket.id,
            None,
            None,
            Some(Some(sprint.id.clone())),
            2_000
        ),
        Err(DocketError::Conflict(_))
    ));
}

#[test]
fn promote_cascades_to_backlog_children() {
    let store = setup();
    let actor = badge("alice");
    let parent = file(&store, &actor, base_input("AP", "Parent", false));
    let child = file(&store, &actor, base_input("AP", "Child", false));
    let grandchild = file(&store, &actor, base_input("AP", "Grandchild", false));
    let blocker = ready_ticket(&store, &actor, "Blocker");

    ok(store.add_relation(&actor, &child.id, RelationKind::Parent, &parent.id, 1_500));
    ok(store.add_relation(
        &actor,
        &grandchild.id,
        RelationKind::Parent,
        &child.id,
        1_500,
    ));
    ok(store.add_dep(&actor, &blocker.id, &child.id, 1_600));

    let promoted = ok(store.promote_ticket(&actor, &parent.id, 2_000));
    assert_eq!(promoted.len(), 3);
    assert_eq!(promoted[0].id, parent.id);
    assert_eq!(promoted[1].id, child.id);
    assert_eq!(promoted[2].id, grandchild.id);
    assert!(matches!(promoted[0].state, TicketState::Ready { .. }));
    assert_eq!(
        promoted[1].state,
        TicketState::Blocked {
            waiting: 1,
            last_epoch: 0
        }
    );
    assert!(matches!(promoted[2].state, TicketState::Ready { .. }));

    assert!(matches!(
        store.promote_ticket(&actor, &parent.id, 3_000),
        Err(DocketError::Conflict(_))
    ));

    let shelved = ok(store.shelve_ticket(&actor, &parent.id, 4_000));
    assert!(matches!(shelved.state, TicketState::Backlog { .. }));
    assert!(matches!(
        store.shelve_ticket(&actor, &parent.id, 5_000),
        Err(DocketError::Conflict(_))
    ));
}

#[test]
fn cancel_refuses_open_dependents() {
    let store = setup();
    let actor = badge("alice");
    let blocker = ready_ticket(&store, &actor, "Blocker");
    let mut input = base_input("AP", "Dependent", true);
    input.blockers = vec![blocker.id.clone()];
    let dependent = file(&store, &actor, input);

    match store.cancel_ticket(&actor, &blocker.id, "stop".to_owned(), 2_000) {
        Err(DocketError::Conflict(msg)) => assert!(msg.contains("dependent")),
        other => panic!("expected conflict, got {other:?}"),
    }

    ok(store.cancel_ticket(&actor, &dependent.id, "not needed".to_owned(), 2_100));
    let cancelled = ok(store.cancel_ticket(&actor, &blocker.id, "stop".to_owned(), 2_200));
    assert!(matches!(cancelled.state, TicketState::Cancelled { .. }));
    assert!(matches!(
        store.cancel_ticket(&actor, &blocker.id, "again".to_owned(), 2_300),
        Err(DocketError::Conflict(_))
    ));
}

#[test]
fn add_dep_states_cycle_and_duplicates() {
    let store = setup();
    let alice = badge("alice");
    let bob = badge("bob");
    let a = ready_ticket(&store, &alice, "A");
    let b = ready_ticket(&store, &alice, "B");
    let c = ready_ticket(&store, &alice, "C");

    // Give B a claim epoch so last_epoch preservation is observable.
    claim(&store, &bob, &b.id, 1_000, 1);
    ok(store.release_ticket(&bob, &b.id, None, 1_100));
    let released = ok(store.get_ticket(&b.id));
    assert_eq!(released.state.last_epoch(), 1);

    ok(store.add_dep(&alice, &a.id, &b.id, 2_000));
    let blocked_b = ok(store.get_ticket(&b.id));
    assert_eq!(
        blocked_b.state,
        TicketState::Blocked {
            waiting: 1,
            last_epoch: 1
        }
    );

    ok(store.add_dep(&alice, &c.id, &b.id, 2_100));
    let blocked_b2 = ok(store.get_ticket(&b.id));
    assert_eq!(
        blocked_b2.state,
        TicketState::Blocked {
            waiting: 2,
            last_epoch: 1
        }
    );

    assert!(matches!(
        store.add_dep(&alice, &a.id, &b.id, 2_200),
        Err(DocketError::Conflict(_))
    ));

    match store.add_dep(&alice, &b.id, &a.id, 2_300) {
        Err(DocketError::Conflict(msg)) => {
            assert_eq!(msg, "dependency cycle detected");
        }
        other => panic!("expected cycle conflict, got {other:?}"),
    }

    let backlog = file(&store, &alice, base_input("AP", "Backlog target", false));
    ok(store.add_dep(&alice, &a.id, &backlog.id, 2_400));
    let backlog_after = ok(store.get_ticket(&backlog.id));
    assert!(matches!(backlog_after.state, TicketState::Backlog { .. }));

    let claimed = ready_ticket(&store, &alice, "Claimed target");
    claim(&store, &bob, &claimed.id, 2_500, 1);
    assert!(matches!(
        store.add_dep(&alice, &a.id, &claimed.id, 2_600),
        Err(DocketError::Conflict(_))
    ));
}

#[test]
fn relations_duplicate_same_project_and_parent_rules() {
    let store = setup();
    let actor = badge("alice");
    let one = ready_ticket(&store, &actor, "One");
    let two = ready_ticket(&store, &actor, "Two");
    let foreign = file(&store, &actor, base_input("ZZ", "Foreign", true));

    assert!(matches!(
        store.add_relation(
            &actor,
            &one.id,
            RelationKind::DuplicateOf,
            &foreign.id,
            2_000
        ),
        Err(DocketError::Conflict(_))
    ));
    ok(store.add_relation(&actor, &one.id, RelationKind::DuplicateOf, &two.id, 2_000));
    ok(store.add_relation(&actor, &one.id, RelationKind::Related, &foreign.id, 2_000));

    let parent = ready_ticket(&store, &actor, "Parent");
    let other_parent = ready_ticket(&store, &actor, "Other parent");
    ok(store.add_relation(&actor, &one.id, RelationKind::Parent, &parent.id, 2_100));
    assert!(matches!(
        store.add_relation(
            &actor,
            &one.id,
            RelationKind::Parent,
            &other_parent.id,
            2_200
        ),
        Err(DocketError::Conflict(_))
    ));

    match store.add_relation(&actor, &parent.id, RelationKind::Parent, &one.id, 2_300) {
        Err(DocketError::Conflict(msg)) => assert!(msg.contains("cycle")),
        other => panic!("expected parent cycle conflict, got {other:?}"),
    }

    assert!(matches!(
        store.add_relation(&actor, &one.id, RelationKind::Related, &one.id, 2_400),
        Err(DocketError::Conflict(_))
    ));

    ok(store.remove_relation(&actor, &one.id, RelationKind::Parent, &parent.id, 2_500));
    ok(store.add_relation(
        &actor,
        &one.id,
        RelationKind::Parent,
        &other_parent.id,
        2_600,
    ));
}

#[test]
fn claim_assignee_gate_max_live_and_owner_override() {
    let store = setup();
    let alice = badge("alice");
    let bob = badge("bob");
    let mut assigned_input = base_input("AP", "Assigned", true);
    assigned_input.assignee = Some(bob.clone());
    let assigned = file(&store, &alice, assigned_input);
    assert!(matches!(
        store.claim_ticket(&alice, &assigned.id, 60_000, None, 1, false, 1_000),
        Err(DocketError::Forbidden(_))
    ));
    let claimed_by_owner =
        ok(store.claim_ticket(&alice, &assigned.id, 60_000, None, 1, true, 1_000));
    assert!(matches!(claimed_by_owner.state, TicketState::Claimed(_)));

    let first = ready_ticket(&store, &alice, "First");
    let second = ready_ticket(&store, &alice, "Second");
    claim(&store, &alice, &first.id, 2_000, 1);
    assert!(matches!(
        store.claim_ticket(&alice, &second.id, 60_000, Some(1), 1, false, 2_100),
        Err(DocketError::Conflict(_))
    ));
    // Renewing own live claim is exempt from max_live.
    let renewed = ok(store.claim_ticket(&alice, &first.id, 60_000, Some(1), 1, false, 2_200));
    assert!(matches!(renewed.state, TicketState::Claimed(_)));

    assert!(matches!(
        store.claim_ticket(&bob, &second.id, 60_000, Some(0), 1, false, 2_300),
        Err(DocketError::Conflict(_))
    ));

    let target = ready_ticket(&store, &alice, "Lease target");
    assert!(matches!(
        store.claim_ticket(&bob, &target.id, 1_000, None, 1, false, 2_400),
        Err(DocketError::Validation(_))
    ));
}

#[test]
fn claim_epoch_fencing_and_expired_takeover() {
    let store = setup();
    let alice = badge("alice");
    let bob = badge("bob");
    let ticket = ready_ticket(&store, &alice, "Fenced");

    let claimed = claim(&store, &alice, &ticket.id, 1_000, 7);
    assert_eq!(claimed.state.last_epoch(), 1);

    assert!(matches!(
        store.renew_ticket(&alice, &ticket.id, Some(99), 60_000, 2_000),
        Err(DocketError::Conflict(_))
    ));
    ok(store.renew_ticket(&alice, &ticket.id, Some(1), 60_000, 2_000));
    assert!(matches!(
        store.release_ticket(&alice, &ticket.id, Some(99), 3_000),
        Err(DocketError::Conflict(_))
    ));
    assert!(matches!(
        store.release_ticket(&bob, &ticket.id, None, 3_000),
        Err(DocketError::Conflict(_))
    ));
    let released = ok(store.release_ticket(&alice, &ticket.id, Some(1), 3_100));
    assert_eq!(released.state, TicketState::Ready { last_epoch: 1 });

    let reclaimed = claim(&store, &bob, &ticket.id, 4_000, 8);
    assert_eq!(reclaimed.state.last_epoch(), 2);

    // Lapsed claim can be taken over with epoch + 1.
    let takeover = ok(store.claim_ticket(&alice, &ticket.id, 60_000, None, 9, false, 70_000));
    assert_eq!(takeover.state.last_epoch(), 3);
}

#[test]
fn submit_status_and_build_link_require_live_claim() {
    let store = setup();
    let alice = badge("alice");
    let bob = badge("bob");
    let ticket = ready_ticket(&store, &alice, "Submit me");
    claim(&store, &alice, &ticket.id, 1_000, 3);

    let linked = ok(store.link_build(&alice, &ticket.id, "build-42".to_owned(), 2_000));
    assert_eq!(linked.build_id.as_deref(), Some("build-42"));
    assert!(matches!(
        store.link_build(&bob, &ticket.id, "build-x".to_owned(), 2_100),
        Err(DocketError::Conflict(_))
    ));

    let event =
        ok(store.update_ticket_status(&alice, &ticket.id, "halfway there".to_owned(), 2_200));
    assert_eq!(event.kind, "ticket.status");
    assert_eq!(event.payload["note"], "halfway there");
    assert!(matches!(
        store.update_ticket_status(&bob, &ticket.id, "snoop".to_owned(), 2_300),
        Err(DocketError::Conflict(_))
    ));

    let submitted = ok(store.submit_ticket(
        &alice,
        &ticket.id,
        Some(1),
        Some("build-43".to_owned()),
        2_400,
    ));
    assert_eq!(submitted.build_id.as_deref(), Some("build-43"));
    assert!(matches!(
        submitted.state,
        TicketState::Review { ref submitter, epoch: 1 } if submitter == &alice
    ));
}

#[test]
fn accept_unblocks_dependents_atomically_and_blocks_self_review() {
    let store = setup();
    let alice = badge("alice");
    let reviewer = badge("reviewer");
    let blocker = ready_ticket(&store, &alice, "Blocker");
    let mut input = base_input("AP", "Dependent", true);
    input.blockers = vec![blocker.id.clone()];
    let dependent = file(&store, &alice, input);
    assert_eq!(dependent.state.kind_name(), "blocked");

    claim(&store, &alice, &blocker.id, 1_000, 1);
    ok(store.submit_ticket(&alice, &blocker.id, None, None, 2_000));

    match store.accept_ticket(&alice, &blocker.id, false, 3_000) {
        Err(DocketError::Forbidden(msg)) => assert!(msg.contains("no_self_review")),
        other => panic!("expected no_self_review, got {other:?}"),
    }
    assert!(matches!(
        store.send_back_ticket(&alice, &blocker.id, "redo".to_owned(), false, 3_100),
        Err(DocketError::Forbidden(_))
    ));

    let accepted = ok(store.accept_ticket(&reviewer, &blocker.id, false, 3_200));
    assert!(matches!(accepted.state, TicketState::Done { .. }));

    let unblocked = ok(store.get_ticket(&dependent.id));
    assert!(matches!(unblocked.state, TicketState::Ready { .. }));

    let blocker_history = ok(store.ticket_history(&blocker.id, 50));
    assert!(blocker_history.iter().any(|e| e.kind == "ticket.accepted"));
    let dependent_history = ok(store.ticket_history(&dependent.id, 50));
    assert!(dependent_history
        .iter()
        .any(|e| e.kind == "ticket.dep_resolved"));

    // Owner override permits self-review.
    let second = ready_ticket(&store, &alice, "Second blocker");
    let mut dep_input = base_input("AP", "Second dependent", true);
    dep_input.blockers = vec![second.id.clone()];
    let second_dep = file(&store, &alice, dep_input);
    claim(&store, &alice, &second.id, 4_000, 1);
    ok(store.submit_ticket(&alice, &second.id, None, None, 5_000));
    ok(store.accept_ticket(&alice, &second.id, true, 6_000));
    let second_after = ok(store.get_ticket(&second_dep.id));
    assert!(matches!(second_after.state, TicketState::Ready { .. }));
}

#[test]
fn send_back_returns_ready_preserving_epoch() {
    let store = setup();
    let alice = badge("alice");
    let reviewer = badge("reviewer");
    let ticket = ready_ticket(&store, &alice, "Send back");
    claim(&store, &alice, &ticket.id, 1_000, 1);
    ok(store.submit_ticket(&alice, &ticket.id, None, None, 2_000));
    let sent =
        ok(store.send_back_ticket(&reviewer, &ticket.id, "needs work".to_owned(), false, 3_000));
    assert_eq!(sent.state, TicketState::Ready { last_epoch: 1 });
}

#[test]
fn sweep_and_revoke_sequence_guards() {
    let store = setup();
    let alice = badge("alice");
    let bob = badge("bob");
    let system = badge("system");
    let first = ready_ticket(&store, &alice, "First claimed");
    let second = ready_ticket(&store, &alice, "Second claimed");
    let third = ready_ticket(&store, &alice, "Third claimed");
    claim(&store, &bob, &first.id, 1_000, 10);
    claim(&store, &bob, &second.id, 1_000, 20);
    claim(&store, &bob, &third.id, 1_000, 30);

    let revoked = ok(store.revoke_claims_for_badge(&system, &bob, 15, "suspended", 2_000));
    assert_eq!(revoked, vec![first.id.clone()]);
    let second_state = ok(store.get_ticket(&second.id));
    assert!(matches!(second_state.state, TicketState::Claimed(_)));

    let revoked_none = ok(store.revoke_claims_for_badge(&system, &bob, 20, "suspended", 2_100));
    assert!(revoked_none.is_empty());

    let revoked_rest = ok(store.revoke_claims_for_badge(&system, &bob, 31, "retired", 2_200));
    assert_eq!(revoked_rest.len(), 2);

    let expiring = ready_ticket(&store, &alice, "Expiring");
    claim(&store, &alice, &expiring.id, 3_000, 1);
    let early = ok(store.sweep_expired_claims(4_000));
    assert!(!early.contains(&expiring.id));
    let swept = ok(store.sweep_expired_claims(3_000 + 60_000));
    assert_eq!(swept, vec![expiring.id.clone()]);
    let after = ok(store.get_ticket(&expiring.id));
    assert!(matches!(after.state, TicketState::Ready { .. }));
}

#[test]
fn queue_needs_search_and_history() {
    let store = setup();
    let alice = badge("alice");
    let bob = badge("bob");

    let mut low = base_input("AP", "Low priority zeta", true);
    low.priority = Priority::Low;
    let low_ticket = file(&store, &alice, low);
    let mut urgent = base_input("AP", "Urgent alpha work", true);
    urgent.priority = Priority::Urgent;
    let urgent_ticket = file(&store, &alice, urgent);
    let mut unprioritized = base_input("AP", "Unprioritized alpha", true);
    unprioritized.priority = Priority::None;
    let unprioritized_ticket = file(&store, &alice, unprioritized);
    let mut assigned_input = base_input("AP", "Assigned alpha", true);
    assigned_input.assignee = Some(bob.clone());
    let assigned_ticket = file(&store, &alice, assigned_input);

    let queue = ok(store.ready_queue(&pkey("AP"), None, 50));
    let queue_ids: Vec<String> = queue.iter().map(|t| t.id.as_str().to_owned()).collect();
    assert_eq!(
        queue_ids.first().map(String::as_str),
        Some(urgent_ticket.id.as_str())
    );
    assert_eq!(
        queue_ids.last().map(String::as_str),
        Some(unprioritized_ticket.id.as_str())
    );
    assert!(queue_ids.contains(&low_ticket.id.as_str().to_owned()));

    let bob_queue = ok(store.ready_queue(&pkey("AP"), Some(&bob), 50));
    let bob_ids: Vec<String> = bob_queue.iter().map(|t| t.id.as_str().to_owned()).collect();
    assert!(bob_ids.contains(&assigned_ticket.id.as_str().to_owned()));
    assert!(bob_ids.contains(&urgent_ticket.id.as_str().to_owned()));

    claim(&store, &alice, &urgent_ticket.id, 1_000, 1);
    ok(store.submit_ticket(&alice, &urgent_ticket.id, None, None, 2_000));
    claim(&store, &bob, &low_ticket.id, 2_100, 1);

    let needs_bob = ok(store.needs_for(&bob, 50));
    let needs_ids: Vec<String> = needs_bob.iter().map(|t| t.id.as_str().to_owned()).collect();
    assert!(needs_ids.contains(&urgent_ticket.id.as_str().to_owned()));
    assert!(needs_ids.contains(&low_ticket.id.as_str().to_owned()));
    assert!(!needs_ids.contains(&assigned_ticket.id.as_str().to_owned()));

    let hits = ok(store.search_tickets("alpha", Some(&pkey("AP")), 50));
    let hit_ids: Vec<String> = hits.iter().map(|t| t.id.as_str().to_owned()).collect();
    assert!(hit_ids.contains(&urgent_ticket.id.as_str().to_owned()));
    assert!(hit_ids.contains(&unprioritized_ticket.id.as_str().to_owned()));

    let punctuated = ok(store.search_tickets("alpha!!! \"(((", None, 50));
    assert!(!punctuated.is_empty());

    let empty_search = ok(store.search_tickets("!!! ???", None, 50));
    assert!(empty_search.is_empty());

    let history = ok(store.ticket_history(&urgent_ticket.id, 50));
    assert!(history.len() >= 3);
    assert!(history.iter().any(|e| e.kind == "ticket.claimed"));
    assert!(history.iter().any(|e| e.kind == "ticket.submitted"));

    let after_first = match history.first() {
        Some(event) => event.seq,
        None => panic!("history must be non-empty"),
    };
    let later = ok(store.events_after(after_first, 50));
    assert!(!later.is_empty());
    assert!(later.iter().all(|e| e.seq > after_first));
}

#[test]
fn file_with_sprint_and_plan_to_sprint() {
    let store = setup();
    let actor = badge("alice");
    let sprint = ok(store.plan_sprint(&pkey("AP"), "S1".to_owned(), "goal".to_owned(), 500));
    let mut input = base_input("AP", "Sprinted", false);
    input.sprint = Some(sprint.id.clone());
    let ticket = file(&store, &actor, input);
    assert_eq!(ticket.sprint.as_deref(), Some(sprint.id.as_str()));

    let movable = ready_ticket(&store, &actor, "Movable");
    let planned = ok(store.plan_ticket(
        &actor,
        &movable.id,
        None,
        None,
        Some(Some(sprint.id.clone())),
        2_000,
    ));
    assert_eq!(planned.sprint.as_deref(), Some(sprint.id.as_str()));
    let cleared = ok(store.plan_ticket(&actor, &movable.id, None, None, Some(None), 2_100));
    assert_eq!(cleared.sprint, None);
}
