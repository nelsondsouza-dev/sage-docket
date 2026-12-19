use crate::error::{DocketError, Result};
use crate::types::{BadgeId, TicketState};

pub fn apply_accept(state: &TicketState, accepted_by: BadgeId) -> Result<(TicketState, BadgeId)> {
    match state {
        TicketState::Review { submitter, .. } => {
            Ok((TicketState::Done { accepted_by }, submitter.clone()))
        }
        other => Err(DocketError::Conflict(format!(
            "cannot accept ticket in state {}",
            other.kind_name()
        ))),
    }
}

pub fn apply_send_back(state: &TicketState) -> Result<(TicketState, BadgeId)> {
    match state {
        TicketState::Review { submitter, epoch } => {
            Ok((TicketState::Ready { last_epoch: *epoch }, submitter.clone()))
        }
        other => Err(DocketError::Conflict(format!(
            "cannot send_back ticket in state {}",
            other.kind_name()
        ))),
    }
}

pub fn apply_cancel(state: &TicketState, by: BadgeId, reason: String) -> Result<TicketState> {
    match state {
        TicketState::Backlog { .. }
        | TicketState::Blocked { .. }
        | TicketState::Ready { .. }
        | TicketState::Claimed(_)
        | TicketState::Review { .. } => Ok(TicketState::Cancelled { by, reason }),
        other => Err(DocketError::Conflict(format!(
            "cannot cancel ticket in state {}",
            other.kind_name()
        ))),
    }
}
