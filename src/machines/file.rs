use crate::error::{DocketError, Result};
use crate::types::TicketState;

pub fn file_state(commit: bool, open_deps: u32) -> TicketState {
    if !commit {
        TicketState::Backlog { last_epoch: 0 }
    } else if open_deps > 0 {
        TicketState::Blocked {
            waiting: open_deps,
            last_epoch: 0,
        }
    } else {
        TicketState::Ready { last_epoch: 0 }
    }
}

pub fn apply_promote(state: &TicketState, open_deps: u32) -> Result<TicketState> {
    match state {
        TicketState::Backlog { last_epoch } => {
            if open_deps > 0 {
                Ok(TicketState::Blocked {
                    waiting: open_deps,
                    last_epoch: *last_epoch,
                })
            } else {
                Ok(TicketState::Ready {
                    last_epoch: *last_epoch,
                })
            }
        }
        other => Err(DocketError::Conflict(format!(
            "cannot promote ticket in state {}",
            other.kind_name()
        ))),
    }
}

pub fn apply_shelve(state: &TicketState) -> Result<TicketState> {
    match state {
        TicketState::Ready { last_epoch } | TicketState::Blocked { last_epoch, .. } => {
            Ok(TicketState::Backlog {
                last_epoch: *last_epoch,
            })
        }
        other => Err(DocketError::Conflict(format!(
            "cannot shelve ticket in state {}",
            other.kind_name()
        ))),
    }
}

pub fn apply_add_blocker(state: &TicketState) -> Result<TicketState> {
    match state {
        TicketState::Backlog { last_epoch } => Ok(TicketState::Backlog {
            last_epoch: *last_epoch,
        }),
        TicketState::Blocked {
            waiting,
            last_epoch,
        } => Ok(TicketState::Blocked {
            waiting: waiting.saturating_add(1),
            last_epoch: *last_epoch,
        }),
        TicketState::Ready { last_epoch } => Ok(TicketState::Blocked {
            waiting: 1,
            last_epoch: *last_epoch,
        }),
        other => Err(DocketError::Conflict(format!(
            "cannot add dependency to ticket in state {}",
            other.kind_name()
        ))),
    }
}

pub fn apply_dep_resolved(state: &TicketState) -> Result<TicketState> {
    match state {
        TicketState::Backlog { last_epoch } => Ok(TicketState::Backlog {
            last_epoch: *last_epoch,
        }),
        TicketState::Blocked {
            waiting,
            last_epoch,
        } => {
            if *waiting <= 1 {
                Ok(TicketState::Ready {
                    last_epoch: *last_epoch,
                })
            } else {
                Ok(TicketState::Blocked {
                    waiting: *waiting - 1,
                    last_epoch: *last_epoch,
                })
            }
        }
        other => Ok(other.clone()),
    }
}
