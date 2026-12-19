use super::{MachineEdge, MachineState};

pub const TLA_ALLOWED_EDGES: &[(MachineState, MachineEdge, MachineState)] = &[
    (
        MachineState::None,
        MachineEdge::FileBacklog,
        MachineState::Backlog,
    ),
    (
        MachineState::None,
        MachineEdge::FileBlocked,
        MachineState::Blocked,
    ),
    (
        MachineState::None,
        MachineEdge::FileReady,
        MachineState::Ready,
    ),
    (
        MachineState::Backlog,
        MachineEdge::PromoteBlocked,
        MachineState::Blocked,
    ),
    (
        MachineState::Backlog,
        MachineEdge::PromoteReady,
        MachineState::Ready,
    ),
    (
        MachineState::Backlog,
        MachineEdge::Cancel,
        MachineState::Cancelled,
    ),
    (
        MachineState::Blocked,
        MachineEdge::DepDoneMore,
        MachineState::Blocked,
    ),
    (
        MachineState::Blocked,
        MachineEdge::DepDoneLast,
        MachineState::Ready,
    ),
    (
        MachineState::Blocked,
        MachineEdge::Shelve,
        MachineState::Backlog,
    ),
    (
        MachineState::Blocked,
        MachineEdge::Cancel,
        MachineState::Cancelled,
    ),
    (
        MachineState::Ready,
        MachineEdge::Claim,
        MachineState::Claimed,
    ),
    (
        MachineState::Ready,
        MachineEdge::Block,
        MachineState::Blocked,
    ),
    (
        MachineState::Ready,
        MachineEdge::Shelve,
        MachineState::Backlog,
    ),
    (
        MachineState::Ready,
        MachineEdge::Cancel,
        MachineState::Cancelled,
    ),
    (
        MachineState::Claimed,
        MachineEdge::Claim,
        MachineState::Claimed,
    ),
    (
        MachineState::Claimed,
        MachineEdge::Renew,
        MachineState::Claimed,
    ),
    (
        MachineState::Claimed,
        MachineEdge::Release,
        MachineState::Ready,
    ),
    (
        MachineState::Claimed,
        MachineEdge::Submit,
        MachineState::Review,
    ),
    (
        MachineState::Claimed,
        MachineEdge::Expire,
        MachineState::Ready,
    ),
    (
        MachineState::Claimed,
        MachineEdge::Revoke,
        MachineState::Ready,
    ),
    (
        MachineState::Claimed,
        MachineEdge::Cancel,
        MachineState::Cancelled,
    ),
    (
        MachineState::Review,
        MachineEdge::Accept,
        MachineState::Done,
    ),
    (
        MachineState::Review,
        MachineEdge::SendBack,
        MachineState::Ready,
    ),
    (
        MachineState::Review,
        MachineEdge::Cancel,
        MachineState::Cancelled,
    ),
];

pub fn next_machine_state(from: MachineState, edge: MachineEdge) -> Option<MachineState> {
    match (from, edge) {
        (MachineState::None, MachineEdge::FileBacklog) => Some(MachineState::Backlog),
        (MachineState::None, MachineEdge::FileBlocked) => Some(MachineState::Blocked),
        (MachineState::None, MachineEdge::FileReady) => Some(MachineState::Ready),
        (MachineState::Backlog, MachineEdge::PromoteBlocked) => Some(MachineState::Blocked),
        (MachineState::Backlog, MachineEdge::PromoteReady) => Some(MachineState::Ready),
        (MachineState::Ready, MachineEdge::Shelve)
        | (MachineState::Blocked, MachineEdge::Shelve) => Some(MachineState::Backlog),
        (MachineState::Ready, MachineEdge::Block) => Some(MachineState::Blocked),
        (MachineState::Blocked, MachineEdge::DepDoneMore) => Some(MachineState::Blocked),
        (MachineState::Blocked, MachineEdge::DepDoneLast) => Some(MachineState::Ready),
        (MachineState::Ready, MachineEdge::Claim)
        | (MachineState::Claimed, MachineEdge::Claim)
        | (MachineState::Claimed, MachineEdge::Renew) => Some(MachineState::Claimed),
        (MachineState::Claimed, MachineEdge::Release)
        | (MachineState::Claimed, MachineEdge::Expire)
        | (MachineState::Claimed, MachineEdge::Revoke) => Some(MachineState::Ready),
        (MachineState::Claimed, MachineEdge::Submit) => Some(MachineState::Review),
        (MachineState::Review, MachineEdge::Accept) => Some(MachineState::Done),
        (MachineState::Review, MachineEdge::SendBack) => Some(MachineState::Ready),
        (
            MachineState::Backlog
            | MachineState::Blocked
            | MachineState::Ready
            | MachineState::Claimed
            | MachineState::Review,
            MachineEdge::Cancel,
        ) => Some(MachineState::Cancelled),
        _ => None,
    }
}
