use serde::{Deserialize, Serialize};

use crate::error::{DocketError, Result};

use super::ProjectKey;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BadgeKind {
    Owner,
    Chief,
    Manager,
    Member,
    Session,
    Worker,
    Reviewer,
    Visitor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Audience {
    InHouse,
    Guest,
}

impl Audience {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::InHouse => "in_house",
            Self::Guest => "guest",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "in_house" => Ok(Self::InHouse),
            "guest" => Ok(Self::Guest),
            _ => Err(DocketError::Validation(format!("invalid audience: {s:?}"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectLife {
    Active,
    Archived,
}

impl ProjectLife {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Archived => "archived",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "active" => Ok(Self::Active),
            "archived" => Ok(Self::Archived),
            _ => Err(DocketError::Validation(format!(
                "invalid project life: {s:?}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub key: ProjectKey,
    pub slug: String,
    pub title: String,
    pub audience: Audience,
    pub life: ProjectLife,
    pub created_at: i64,
    pub updated_at: i64,
}
