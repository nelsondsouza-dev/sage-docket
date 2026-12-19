mod claim;
mod file;
mod review;
mod table;

pub use claim::{
    apply_claim, apply_expire, apply_release, apply_renew, apply_revoke, apply_submit,
};
pub use file::{apply_add_blocker, apply_dep_resolved, apply_promote, apply_shelve, file_state};
pub use review::{apply_accept, apply_cancel, apply_send_back};
pub use table::{next_machine_state, TLA_ALLOWED_EDGES};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MachineState {
    None,
    Backlog,
    Blocked,
    Ready,
    Claimed,
    Review,
    Done,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MachineEdge {
    FileBacklog,
    FileBlocked,
    FileReady,
    PromoteBlocked,
    PromoteReady,
    Shelve,
    Block,
    DepDoneMore,
    DepDoneLast,
    Claim,
    Renew,
    Release,
    Submit,
    Expire,
    Revoke,
    Accept,
    SendBack,
    Cancel,
}

#[cfg(test)]
mod tests;
