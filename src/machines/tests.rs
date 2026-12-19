use super::*;
use crate::error::{DocketError, Result};
use crate::types::{BadgeId, Claim, TicketState, MAX_LEASE_MS, MIN_LEASE_MS};

const ALL_STATES: [MachineState; 8] = [
    MachineState::None,
    MachineState::Backlog,
    MachineState::Blocked,
    MachineState::Ready,
    MachineState::Claimed,
    MachineState::Review,
    MachineState::Done,
    MachineState::Cancelled,
];

const ALL_EDGES: [MachineEdge; 18] = [
    MachineEdge::FileBacklog,
    MachineEdge::FileBlocked,
    MachineEdge::FileReady,
    MachineEdge::PromoteBlocked,
    MachineEdge::PromoteReady,
    MachineEdge::Shelve,
    MachineEdge::Block,
    MachineEdge::DepDoneMore,
    MachineEdge::DepDoneLast,
    MachineEdge::Claim,
    MachineEdge::Renew,
    MachineEdge::Release,
    MachineEdge::Submit,
    MachineEdge::Expire,
    MachineEdge::Revoke,
    MachineEdge::Accept,
    MachineEdge::SendBack,
    MachineEdge::Cancel,
];

fn badge(raw: &str) -> BadgeId {
    match BadgeId::parse(raw) {
        Ok(value) => value,
        Err(err) => panic!("invalid test badge {raw:?}: {err}"),
    }
}

fn ok<T>(result: Result<T>) -> T {
    match result {
        Ok(value) => value,
        Err(err) => panic!("expected Ok, got {err:?}"),
    }
}

fn expect_err<T>(result: Result<T>) -> DocketError {
    match result {
        Ok(_) => panic!("expected an error, got Ok"),
        Err(err) => err,
    }
}

fn expect_conflict<T>(result: Result<T>) {
    match expect_err(result) {
        DocketError::Conflict(_) => {}
        other => panic!("expected conflict, got {other:?}"),
    }
}

fn claim_state(holder: &str, epoch: u64, until: i64, seq: i64) -> TicketState {
    TicketState::Claimed(Claim {
        holder: badge(holder),
        epoch,
        until,
        badge_stream_seq: seq,
    })
}

#[test]
fn tla_table_lists_each_from_edge_pair_once() {
    assert_eq!(TLA_ALLOWED_EDGES.len(), 24);
    for (index, &(from, edge, _)) in TLA_ALLOWED_EDGES.iter().enumerate() {
        for &(other_from, other_edge, _) in &TLA_ALLOWED_EDGES[index + 1..] {
            assert!(
                !(from == other_from && edge == other_edge),
                "duplicate table entry for {from:?} + {edge:?}"
            );
        }
    }
}

#[test]
fn tla_edges_match_next_machine_state_bidirectionally() {
    for &(from, edge, expected_to) in TLA_ALLOWED_EDGES {
        assert_eq!(
            next_machine_state(from, edge),
            Some(expected_to),
            "documented edge {from:?} + {edge:?} must lead to {expected_to:?}"
        );
    }

    for from in ALL_STATES {
        for edge in ALL_EDGES {
            match next_machine_state(from, edge) {
                Some(to) => assert!(
                    TLA_ALLOWED_EDGES.contains(&(from, edge, to)),
                    "undocumented transition {from:?} + {edge:?} -> {to:?}"
                ),
                None => assert!(
                    !TLA_ALLOWED_EDGES
                        .iter()
                        .any(|&(f, e, _)| f == from && e == edge),
                    "table documents {from:?} + {edge:?} but implementation rejects it"
                ),
            }
        }
    }
}

#[test]
fn terminal_states_have_no_outgoing_edges() {
    for edge in ALL_EDGES {
        assert_eq!(next_machine_state(MachineState::Done, edge), None);
        assert_eq!(next_machine_state(MachineState::Cancelled, edge), None);
    }
}

#[test]
fn file_state_follows_commit_and_open_dependencies() {
    assert_eq!(file_state(false, 0), TicketState::Backlog { last_epoch: 0 });
    assert_eq!(file_state(false, 7), TicketState::Backlog { last_epoch: 0 });
    assert_eq!(file_state(true, 0), TicketState::Ready { last_epoch: 0 });
    assert_eq!(
        file_state(true, 3),
        TicketState::Blocked {
            waiting: 3,
            last_epoch: 0
        }
    );
}

#[test]
fn apply_promote_moves_backlog_and_preserves_epoch() {
    let backlog = TicketState::Backlog { last_epoch: 7 };
    assert_eq!(
        ok(apply_promote(&backlog, 0)),
        TicketState::Ready { last_epoch: 7 }
    );
    assert_eq!(
        ok(apply_promote(&backlog, 2)),
        TicketState::Blocked {
            waiting: 2,
            last_epoch: 7
        }
    );
    expect_conflict(apply_promote(&TicketState::Ready { last_epoch: 1 }, 0));
    expect_conflict(apply_promote(&claim_state("alice", 1, 9_000, 0), 0));
}

#[test]
fn apply_shelve_returns_ready_and_blocked_to_backlog() {
    assert_eq!(
        ok(apply_shelve(&TicketState::Ready { last_epoch: 5 })),
        TicketState::Backlog { last_epoch: 5 }
    );
    assert_eq!(
        ok(apply_shelve(&TicketState::Blocked {
            waiting: 2,
            last_epoch: 9
        })),
        TicketState::Backlog { last_epoch: 9 }
    );
    expect_conflict(apply_shelve(&TicketState::Backlog { last_epoch: 1 }));
    expect_conflict(apply_shelve(&claim_state("alice", 1, 9_000, 0)));
}

#[test]
fn apply_add_blocker_preserves_last_epoch() {
    assert_eq!(
        ok(apply_add_blocker(&TicketState::Backlog { last_epoch: 4 })),
        TicketState::Backlog { last_epoch: 4 }
    );
    assert_eq!(
        ok(apply_add_blocker(&TicketState::Blocked {
            waiting: 2,
            last_epoch: 8
        })),
        TicketState::Blocked {
            waiting: 3,
            last_epoch: 8
        }
    );
    assert_eq!(
        ok(apply_add_blocker(&TicketState::Ready { last_epoch: 6 })),
        TicketState::Blocked {
            waiting: 1,
            last_epoch: 6
        }
    );
    expect_conflict(apply_add_blocker(&claim_state("alice", 1, 9_000, 0)));
    expect_conflict(apply_add_blocker(&TicketState::Review {
        submitter: badge("alice"),
        epoch: 1,
    }));
}

#[test]
fn apply_dep_resolved_decrements_waiting_and_releases_ready() {
    assert_eq!(
        ok(apply_dep_resolved(&TicketState::Blocked {
            waiting: 3,
            last_epoch: 8
        })),
        TicketState::Blocked {
            waiting: 2,
            last_epoch: 8
        }
    );
    assert_eq!(
        ok(apply_dep_resolved(&TicketState::Blocked {
            waiting: 1,
            last_epoch: 8
        })),
        TicketState::Ready { last_epoch: 8 }
    );
    assert_eq!(
        ok(apply_dep_resolved(&TicketState::Backlog { last_epoch: 3 })),
        TicketState::Backlog { last_epoch: 3 }
    );
    let ready = TicketState::Ready { last_epoch: 2 };
    assert_eq!(ok(apply_dep_resolved(&ready)), ready);
}

#[test]
fn apply_claim_from_ready_increments_epoch() {
    let state = TicketState::Ready { last_epoch: 4 };
    assert_eq!(
        ok(apply_claim(&state, badge("alice"), 1_000, 60_000, 12)),
        claim_state("alice", 5, 61_000, 12)
    );
}

#[test]
fn apply_claim_renews_live_own_claim_without_incrementing_epoch() {
    let state = claim_state("alice", 7, 5_000, 3);
    // badge_stream_seq is monotonic (max) on a live renewal.
    assert_eq!(
        ok(apply_claim(&state, badge("alice"), 1_000, 90_000, 9)),
        claim_state("alice", 7, 91_000, 9)
    );
    assert_eq!(
        ok(apply_claim(&state, badge("alice"), 1_000, 90_000, 2)),
        claim_state("alice", 7, 91_000, 3)
    );
}

#[test]
fn apply_claim_takes_over_expired_claim_and_increments_epoch() {
    let expired_for_owner = claim_state("alice", 7, 500, 3);
    assert_eq!(
        ok(apply_claim(
            &expired_for_owner,
            badge("alice"),
            500,
            60_000,
            8
        )),
        claim_state("alice", 8, 60_500, 8)
    );
    let expired_for_foreign = claim_state("carol", 2, 999, 3);
    assert_eq!(
        ok(apply_claim(
            &expired_for_foreign,
            badge("dave"),
            1_000,
            60_000,
            8
        )),
        claim_state("dave", 3, 61_000, 8)
    );
}

#[test]
fn apply_claim_conflicts_on_live_foreign_claim() {
    let state = claim_state("carol", 2, 99_000, 3);
    expect_conflict(apply_claim(&state, badge("dave"), 1_000, 60_000, 8));
}

#[test]
fn apply_claim_rejects_states_other_than_ready_or_claimed() {
    expect_conflict(apply_claim(
        &TicketState::Backlog { last_epoch: 1 },
        badge("alice"),
        1_000,
        60_000,
        0,
    ));
    expect_conflict(apply_claim(
        &TicketState::Blocked {
            waiting: 1,
            last_epoch: 1,
        },
        badge("alice"),
        1_000,
        60_000,
        0,
    ));
    expect_conflict(apply_claim(
        &TicketState::Done {
            accepted_by: badge("alice"),
        },
        badge("bob"),
        1_000,
        60_000,
        0,
    ));
}

#[test]
fn apply_claim_enforces_lease_bounds() {
    let state = TicketState::Ready { last_epoch: 0 };
    for lease_ms in [MIN_LEASE_MS, MAX_LEASE_MS] {
        assert!(ok(apply_claim(&state, badge("alice"), 0, lease_ms, 0)) != state);
    }
    for lease_ms in [MIN_LEASE_MS - 1, 0, -1, MAX_LEASE_MS + 1] {
        assert!(
            matches!(
                expect_err(apply_claim(&state, badge("alice"), 0, lease_ms, 0)),
                DocketError::Validation(_)
            ),
            "lease {lease_ms} must be refused"
        );
    }
}

#[test]
fn apply_renew_requires_holder_epoch_and_live_lease() {
    let state = claim_state("alice", 7, 5_000, 11);
    assert_eq!(
        ok(apply_renew(
            &state,
            &badge("alice"),
            Some(7),
            1_000,
            120_000
        )),
        claim_state("alice", 7, 121_000, 11)
    );
    assert_eq!(
        ok(apply_renew(&state, &badge("alice"), None, 1_000, 120_000)),
        claim_state("alice", 7, 121_000, 11)
    );
    expect_conflict(apply_renew(
        &state,
        &badge("mallory"),
        Some(7),
        1_000,
        60_000,
    ));
    expect_conflict(apply_renew(&state, &badge("alice"), Some(6), 1_000, 60_000));
    let expired = claim_state("alice", 7, 1_000, 11);
    expect_conflict(apply_renew(
        &expired,
        &badge("alice"),
        Some(7),
        1_000,
        60_000,
    ));
    expect_conflict(apply_renew(
        &TicketState::Ready { last_epoch: 7 },
        &badge("alice"),
        Some(7),
        1_000,
        60_000,
    ));
    assert!(matches!(
        expect_err(apply_renew(&state, &badge("alice"), Some(7), 1_000, 59_999)),
        DocketError::Validation(_)
    ));
}

#[test]
fn apply_release_returns_ready_with_claim_epoch() {
    let state = claim_state("alice", 7, 5_000, 11);
    assert_eq!(
        ok(apply_release(&state, &badge("alice"), Some(7), 1_000)),
        TicketState::Ready { last_epoch: 7 }
    );
    assert_eq!(
        ok(apply_release(&state, &badge("alice"), None, 1_000)),
        TicketState::Ready { last_epoch: 7 }
    );
    expect_conflict(apply_release(&state, &badge("mallory"), Some(7), 1_000));
    expect_conflict(apply_release(&state, &badge("alice"), Some(8), 1_000));
    let expired = claim_state("alice", 7, 999, 11);
    expect_conflict(apply_release(&expired, &badge("alice"), Some(7), 1_000));
    expect_conflict(apply_release(
        &TicketState::Ready { last_epoch: 7 },
        &badge("alice"),
        None,
        1_000,
    ));
}

#[test]
fn apply_submit_moves_to_review_with_same_epoch() {
    let state = claim_state("alice", 7, 5_000, 11);
    assert_eq!(
        ok(apply_submit(&state, &badge("alice"), Some(7), 1_000)),
        TicketState::Review {
            submitter: badge("alice"),
            epoch: 7
        }
    );
    expect_conflict(apply_submit(&state, &badge("mallory"), Some(7), 1_000));
    expect_conflict(apply_submit(&state, &badge("alice"), Some(6), 1_000));
    let expired = claim_state("alice", 7, 1_000, 11);
    expect_conflict(apply_submit(&expired, &badge("alice"), None, 1_000));
    expect_conflict(apply_submit(
        &TicketState::Ready { last_epoch: 7 },
        &badge("alice"),
        None,
        1_000,
    ));
}

#[test]
fn apply_expire_only_frees_lapsed_claims() {
    assert_eq!(
        apply_expire(&claim_state("alice", 7, 1_000, 11), 1_000),
        Some(TicketState::Ready { last_epoch: 7 })
    );
    assert_eq!(
        apply_expire(&claim_state("alice", 7, 1_001, 11), 1_000),
        None
    );
    assert_eq!(
        apply_expire(&TicketState::Ready { last_epoch: 1 }, 99_000),
        None
    );
}

#[test]
fn apply_revoke_requires_event_seq_strictly_greater_than_claim_seq() {
    let state = claim_state("alice", 7, 90_000, 40);
    assert_eq!(
        apply_revoke(&state, 41),
        Some(TicketState::Ready { last_epoch: 7 })
    );
    // ConsumerFreesOnlyEarlierClaims: earlier or equal events never free.
    assert_eq!(apply_revoke(&state, 40), None);
    assert_eq!(apply_revoke(&state, 1), None);
    assert_eq!(
        apply_revoke(&TicketState::Ready { last_epoch: 7 }, 9_999),
        None
    );
}

#[test]
fn apply_accept_and_send_back_preserve_epoch_and_return_submitter() {
    let review = TicketState::Review {
        submitter: badge("alice"),
        epoch: 9,
    };
    assert_eq!(
        ok(apply_accept(&review, badge("reviewer"))),
        (
            TicketState::Done {
                accepted_by: badge("reviewer")
            },
            badge("alice")
        )
    );
    assert_eq!(
        ok(apply_send_back(&review)),
        (TicketState::Ready { last_epoch: 9 }, badge("alice"))
    );
    expect_conflict(apply_accept(
        &TicketState::Ready { last_epoch: 9 },
        badge("reviewer"),
    ));
    expect_conflict(apply_send_back(&claim_state("alice", 9, 9_000, 0)));
}

#[test]
fn apply_cancel_covers_every_non_terminal_state() {
    let states = [
        TicketState::Backlog { last_epoch: 1 },
        TicketState::Blocked {
            waiting: 1,
            last_epoch: 1,
        },
        TicketState::Ready { last_epoch: 1 },
        claim_state("alice", 1, 9_000, 0),
        TicketState::Review {
            submitter: badge("alice"),
            epoch: 1,
        },
    ];
    for state in states {
        assert_eq!(
            ok(apply_cancel(
                &state,
                badge("carol"),
                "no longer needed".to_owned()
            )),
            TicketState::Cancelled {
                by: badge("carol"),
                reason: "no longer needed".to_owned()
            }
        );
    }
    expect_conflict(apply_cancel(
        &TicketState::Done {
            accepted_by: badge("alice"),
        },
        badge("carol"),
        "late".to_owned(),
    ));
    expect_conflict(apply_cancel(
        &TicketState::Cancelled {
            by: badge("alice"),
            reason: "first".to_owned(),
        },
        badge("carol"),
        "second".to_owned(),
    ));
}

#[test]
fn claim_revoke_submit_accept_happy_path_keeps_epoch_accounting() {
    let ready = TicketState::Ready { last_epoch: 2 };
    let claimed = ok(apply_claim(&ready, badge("alice"), 100, 60_000, 4));
    let review = ok(apply_submit(&claimed, &badge("alice"), Some(3), 200));
    assert_eq!(
        ok(apply_accept(&review, badge("reviewer"))).0,
        TicketState::Done {
            accepted_by: badge("reviewer")
        }
    );
    let ready_after_revoke_at_seq_5 = apply_revoke(&claimed, 5);
    assert_eq!(
        ready_after_revoke_at_seq_5,
        Some(TicketState::Ready { last_epoch: 3 })
    );
}
