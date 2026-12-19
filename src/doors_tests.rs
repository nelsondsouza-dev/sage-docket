use super::*;
use crate::error::DocketError;
use crate::types::{
    Audience, BadgeId, BadgeKind, Caller, DocketDoorGrant, DoorScope, Project, ProjectKey,
    ProjectLife,
};

const ALL_RIGHTS: [Right; 8] = [
    Right::Read,
    Right::File,
    Right::Describe,
    Right::Decide,
    Right::Plan,
    Right::Claim,
    Right::Review,
    Right::Administer,
];

fn badge(raw: &str) -> BadgeId {
    match BadgeId::parse(raw) {
        Ok(value) => value,
        Err(err) => panic!("invalid test badge {raw:?}: {err}"),
    }
}

fn project_key(raw: &str) -> ProjectKey {
    match ProjectKey::parse(raw) {
        Ok(value) => value,
        Err(err) => panic!("invalid test project key {raw:?}: {err}"),
    }
}

fn ok(result: Result<()>) {
    if let Err(err) = result {
        panic!("expected Ok, got {err:?}");
    }
}

fn grant(right: &str, scope: DoorScope, max_live: Option<u32>) -> DocketDoorGrant {
    DocketDoorGrant {
        right: right.to_owned(),
        scope,
        max_live,
    }
}

fn caller(kind: BadgeKind, badge_id: &str, doors: Vec<DocketDoorGrant>) -> Caller {
    Caller {
        badge: badge(badge_id),
        handle: badge_id.to_owned(),
        kind,
        session_id: "session-1".to_owned(),
        doors,
        current_stream_seq: 0,
    }
}

fn plain_caller() -> Caller {
    caller(BadgeKind::Member, "member-1", Vec::new())
}

fn project(audience: Audience) -> Project {
    Project {
        key: project_key("DOC"),
        slug: "DOC".to_owned(),
        title: "Docket".to_owned(),
        audience,
        life: ProjectLife::Active,
        created_at: 0,
        updated_at: 0,
    }
}

#[test]
fn every_right_has_its_canonical_name() {
    let names = ALL_RIGHTS.map(|right| right.as_str());
    assert_eq!(
        names,
        [
            "read",
            "file",
            "describe",
            "decide",
            "plan",
            "claim",
            "review",
            "administer"
        ]
    );
    assert_eq!(SERVICE_NAME, "docket");
}

#[test]
fn explicit_grant_opens_exactly_its_right() {
    for right in ALL_RIGHTS {
        let member = caller(
            BadgeKind::Member,
            "member-1",
            vec![grant(right.as_str(), DoorScope::All, None)],
        );
        ok(require_right(&member, right));
        assert!(member.has_right(right.as_str()));
        for other in ALL_RIGHTS {
            if other != right {
                assert!(matches!(
                    require_right(&member, other),
                    Err(DocketError::DoorClosed { .. })
                ));
            }
        }
    }
}

#[test]
fn missing_grant_closes_door_with_service_scoped_name() {
    let member = plain_caller();
    for right in ALL_RIGHTS {
        match require_right(&member, right) {
            Err(DocketError::DoorClosed { door, detail }) => {
                assert_eq!(door, format!("docket:{}", right.as_str()));
                assert!(detail.contains(right.as_str()));
            }
            result => panic!(
                "expected DoorClosed for {right:?}, got {:?}",
                result.map(|_| ())
            ),
        }
    }
}

#[test]
fn owner_and_chief_implicitly_hold_every_right() {
    for kind in [BadgeKind::Owner, BadgeKind::Chief] {
        let privileged = caller(kind, "privileged-1", Vec::new());
        for right in ALL_RIGHTS {
            ok(require_right(&privileged, right));
            ok(require_global_right(&privileged, right));
            ok(require_right_on(
                &privileged,
                right,
                Some(&project_key("DOC")),
            ));
        }
        assert_eq!(privileged.claim_limit(), None);
        assert_eq!(privileged.claim_limit_on(&project_key("DOC")), None);
    }
    // Even an explicit finite claim grant cannot limit Owner/Chief.
    for kind in [BadgeKind::Owner, BadgeKind::Chief] {
        let privileged = caller(
            kind,
            "privileged-1",
            vec![grant("claim", DoorScope::All, Some(1))],
        );
        assert_eq!(privileged.claim_limit(), None);
        assert_eq!(privileged.claim_limit_on(&project_key("DOC")), None);
    }
}

#[test]
fn non_privileged_kinds_never_get_implicit_rights() {
    for kind in [
        BadgeKind::Manager,
        BadgeKind::Member,
        BadgeKind::Session,
        BadgeKind::Worker,
        BadgeKind::Reviewer,
        BadgeKind::Visitor,
    ] {
        let member = caller(kind, "ordinary-1", Vec::new());
        for right in ALL_RIGHTS {
            assert!(!member.has_right(right.as_str()), "{kind:?}");
            assert!(!member.has_global_right(right.as_str()), "{kind:?}");
        }
    }
}

#[test]
fn all_scope_grant_applies_to_any_project_and_without_project() {
    let member = caller(
        BadgeKind::Member,
        "member-1",
        vec![grant("claim", DoorScope::All, Some(3))],
    );
    // DoorScope::All matches any project and an unscoped/global check.
    assert!(member.has_right("claim"));
    assert!(member.has_global_right("claim"));
    ok(require_global_right(&member, Right::Claim));
    assert!(member.has_right_on("claim", Some(&project_key("DOC"))));
    assert!(member.has_right_on("claim", Some(&project_key("ZZ"))));
    ok(require_right_on(
        &member,
        Right::Claim,
        Some(&project_key("DOC")),
    ));
}

#[test]
fn project_scope_grant_applies_only_to_the_named_project() {
    let member = caller(
        BadgeKind::Member,
        "member-1",
        vec![grant(
            "plan",
            DoorScope::Project {
                slug: "DOC".to_owned(),
            },
            None,
        )],
    );
    assert!(member.has_right_on("plan", Some(&project_key("DOC"))));
    assert!(!member.has_right_on("plan", Some(&project_key("ZZ"))));
    assert!(matches!(
        require_right_on(&member, Right::Plan, Some(&project_key("ZZ"))),
        Err(DocketError::DoorClosed { .. })
    ));
    // Project scope matches unscoped right check, but NEVER global right check.
    ok(require_right(&member, Right::Plan));
    assert!(!member.has_global_right("plan"));
    assert!(matches!(
        require_global_right(&member, Right::Plan),
        Err(DocketError::DoorClosed { .. })
    ));
}

#[test]
fn channel_scope_never_opens_a_project_scoped_right() {
    let member = caller(
        BadgeKind::Member,
        "member-1",
        vec![grant(
            "file",
            DoorScope::Channel {
                slug: "DOC".to_owned(),
            },
            None,
        )],
    );
    assert!(!member.has_right_on("file", Some(&project_key("DOC"))));
    assert!(matches!(
        require_right_on(&member, Right::File, Some(&project_key("DOC"))),
        Err(DocketError::DoorClosed { .. })
    ));
    assert!(!member.has_right("file"));
    assert!(matches!(
        require_right(&member, Right::File),
        Err(DocketError::DoorClosed { .. })
    ));
    assert!(!member.has_global_right("file"));
    assert!(matches!(
        require_global_right(&member, Right::File),
        Err(DocketError::DoorClosed { .. })
    ));
}

#[test]
fn claim_limit_on_picks_max_for_matching_project_grants() {
    let member = caller(
        BadgeKind::Member,
        "member-1",
        vec![
            grant("claim", DoorScope::All, Some(2)),
            grant(
                "claim",
                DoorScope::Project {
                    slug: "DOC".to_owned(),
                },
                Some(5),
            ),
            grant(
                "claim",
                DoorScope::Project {
                    slug: "ZZ".to_owned(),
                },
                Some(9),
            ),
            grant(
                "claim",
                DoorScope::Channel {
                    slug: "DOC".to_owned(),
                },
                Some(99),
            ),
            grant("read", DoorScope::All, Some(50)),
        ],
    );
    // DOC: All(2) and Project DOC(5) match; ZZ and Channel are ignored.
    assert_eq!(member.claim_limit_on(&project_key("DOC")), Some(5));
    // ZZ: All(2) and Project ZZ(9) match.
    assert_eq!(member.claim_limit_on(&project_key("ZZ")), Some(9));
    // Unscoped claim_limit takes the max over every claim grant.
    assert_eq!(member.claim_limit(), Some(99));
}

#[test]
fn claim_limit_is_none_without_a_claim_grant_or_max_live() {
    assert_eq!(plain_caller().claim_limit(), None);
    let unbounded = caller(
        BadgeKind::Member,
        "member-1",
        vec![grant("claim", DoorScope::All, None)],
    );
    assert_eq!(unbounded.claim_limit(), None);
    assert_eq!(unbounded.claim_limit_on(&project_key("DOC")), None);
    // A matching bound beats a None bound; unmatched projects stay None.
    let mixed = caller(
        BadgeKind::Member,
        "member-1",
        vec![
            grant(
                "claim",
                DoorScope::Project {
                    slug: "DOC".to_owned(),
                },
                None,
            ),
            grant("claim", DoorScope::All, Some(4)),
        ],
    );
    assert_eq!(mixed.claim_limit_on(&project_key("DOC")), Some(4));
    let doc_only = caller(
        BadgeKind::Member,
        "member-1",
        vec![grant(
            "claim",
            DoorScope::Project {
                slug: "DOC".to_owned(),
            },
            Some(4),
        )],
    );
    assert_eq!(doc_only.claim_limit_on(&project_key("ZZ")), None);
    assert_eq!(doc_only.claim_limit(), Some(4));
}

#[test]
fn guest_wall_blocks_visitors_only_from_in_house_projects() {
    let visitor = caller(BadgeKind::Visitor, "visitor-1", Vec::new());
    ok(check_guest_wall(&visitor, &project(Audience::Guest)));
    match check_guest_wall(&visitor, &project(Audience::InHouse)) {
        Err(DocketError::GuestWall { audience, badge }) => {
            assert_eq!(audience, "in_house");
            assert_eq!(badge, "visitor-1");
        }
        result => panic!("expected GuestWall, got {:?}", result.map(|_| ())),
    }
    for kind in [
        BadgeKind::Owner,
        BadgeKind::Chief,
        BadgeKind::Manager,
        BadgeKind::Member,
        BadgeKind::Session,
        BadgeKind::Worker,
        BadgeKind::Reviewer,
    ] {
        let member = caller(kind, "insider-1", Vec::new());
        ok(check_guest_wall(&member, &project(Audience::InHouse)));
        ok(check_guest_wall(&member, &project(Audience::Guest)));
    }
}

#[test]
fn review_separation_refuses_submitter_unless_owner() {
    let submitter = badge("submitter-1");
    for kind in [
        BadgeKind::Chief,
        BadgeKind::Manager,
        BadgeKind::Member,
        BadgeKind::Session,
        BadgeKind::Worker,
        BadgeKind::Reviewer,
        BadgeKind::Visitor,
    ] {
        let same = caller(kind, "submitter-1", Vec::new());
        assert!(
            matches!(
                check_review_separation(&same, &submitter),
                Err(DocketError::Forbidden(_))
            ),
            "{kind:?} must not self-review"
        );
        let other = caller(kind, "reviewer-1", Vec::new());
        ok(check_review_separation(&other, &submitter));
    }
    let owner_same = caller(BadgeKind::Owner, "submitter-1", Vec::new());
    ok(check_review_separation(&owner_same, &submitter));
}

#[test]
fn assignee_gate_blocks_foreign_claimers_unless_owner() {
    let assignee = badge("assignee-1");
    for kind in [
        BadgeKind::Chief,
        BadgeKind::Manager,
        BadgeKind::Member,
        BadgeKind::Session,
        BadgeKind::Worker,
        BadgeKind::Reviewer,
        BadgeKind::Visitor,
    ] {
        let named = caller(kind, "assignee-1", Vec::new());
        ok(check_assignee_gate(&named, Some(&assignee)));
        ok(check_assignee_gate(&named, None));
        let foreign = caller(kind, "other-1", Vec::new());
        assert!(matches!(
            check_assignee_gate(&foreign, Some(&assignee)),
            Err(DocketError::Forbidden(_))
        ));
        ok(check_assignee_gate(&foreign, None));
    }
    let owner_foreign = caller(BadgeKind::Owner, "owner-1", Vec::new());
    ok(check_assignee_gate(&owner_foreign, Some(&assignee)));
    ok(check_assignee_gate(&owner_foreign, None));
}
