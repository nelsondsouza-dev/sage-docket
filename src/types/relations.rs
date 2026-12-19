use serde::{Deserialize, Serialize};

use crate::error::{DocketError, Result};

use super::{BadgeId, TicketId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationKind {
    Parent,
    Related,
    DuplicateOf,
}

impl RelationKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Parent => "parent",
            Self::Related => "related",
            Self::DuplicateOf => "duplicate_of",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "parent" => Ok(Self::Parent),
            "related" => Ok(Self::Related),
            "duplicate_of" => Ok(Self::DuplicateOf),
            _ => Err(DocketError::Validation(format!(
                "invalid relation kind: {s:?}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relation {
    pub from: TicketId,
    pub kind: RelationKind,
    pub to: TicketId,
    pub created_by: BadgeId,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dependency {
    pub blocker: TicketId,
    pub blocked: TicketId,
    pub created_by: BadgeId,
    pub created_at: i64,
}
