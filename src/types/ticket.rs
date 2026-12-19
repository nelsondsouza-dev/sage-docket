use serde::{Deserialize, Serialize};

use crate::error::{DocketError, Result};

use super::{BadgeId, ProjectKey, TicketId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum Priority {
    None = 0,
    Urgent = 1,
    High = 2,
    Medium = 3,
    Low = 4,
}

impl Priority {
    pub fn from_u8(v: u8) -> Result<Self> {
        match v {
            0 => Ok(Self::None),
            1 => Ok(Self::Urgent),
            2 => Ok(Self::High),
            3 => Ok(Self::Medium),
            4 => Ok(Self::Low),
            _ => Err(DocketError::Validation(format!(
                "priority must be 0..=4, got {v}"
            ))),
        }
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "0" | "none" => Ok(Self::None),
            "1" | "urgent" => Ok(Self::Urgent),
            "2" | "high" => Ok(Self::High),
            "3" | "medium" => Ok(Self::Medium),
            "4" | "low" => Ok(Self::Low),
            _ => Err(DocketError::Validation(format!(
                "invalid priority: {raw:?}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    pub holder: BadgeId,
    pub epoch: u64,
    pub until: i64,
    pub badge_stream_seq: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TicketState {
    Backlog { last_epoch: u64 },
    Blocked { waiting: u32, last_epoch: u64 },
    Ready { last_epoch: u64 },
    Claimed(Claim),
    Review { submitter: BadgeId, epoch: u64 },
    Done { accepted_by: BadgeId },
    Cancelled { by: BadgeId, reason: String },
}

impl TicketState {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::Backlog { .. } => "backlog",
            Self::Blocked { .. } => "blocked",
            Self::Ready { .. } => "ready",
            Self::Claimed(_) => "claimed",
            Self::Review { .. } => "review",
            Self::Done { .. } => "done",
            Self::Cancelled { .. } => "cancelled",
        }
    }

    pub fn last_epoch(&self) -> u64 {
        match self {
            Self::Backlog { last_epoch }
            | Self::Blocked { last_epoch, .. }
            | Self::Ready { last_epoch } => *last_epoch,
            Self::Claimed(c) => c.epoch,
            Self::Review { epoch, .. } => *epoch,
            Self::Done { .. } | Self::Cancelled { .. } => 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ticket {
    pub id: TicketId,
    pub project: ProjectKey,
    pub seq: u64,
    pub title: String,
    pub description: String,
    pub plan: String,
    pub priority: Priority,
    pub labels: Vec<String>,
    pub state: TicketState,
    pub assignee: Option<BadgeId>,
    pub sprint: Option<String>,
    pub build_id: Option<String>,
    pub created_by: BadgeId,
    pub created_at: i64,
    pub updated_at: i64,
}
