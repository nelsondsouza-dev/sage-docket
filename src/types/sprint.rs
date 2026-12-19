use serde::{Deserialize, Serialize};

use crate::error::{DocketError, Result};

use super::ProjectKey;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SprintLife {
    Planned,
    Active,
    Closed,
    Dropped,
}

impl SprintLife {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Active => "active",
            Self::Closed => "closed",
            Self::Dropped => "dropped",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "planned" => Ok(Self::Planned),
            "active" => Ok(Self::Active),
            "closed" => Ok(Self::Closed),
            "dropped" => Ok(Self::Dropped),
            _ => Err(DocketError::Validation(format!(
                "invalid sprint life: {s:?}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sprint {
    pub id: String,
    pub project: ProjectKey,
    pub name: String,
    pub goal: String,
    pub life: SprintLife,
    pub started_at: Option<i64>,
    pub closed_at: Option<i64>,
    pub created_at: i64,
}
