use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::{DocketError, Result};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProjectKey(String);

impl ProjectKey {
    pub fn parse(raw: &str) -> Result<Self> {
        let bytes = raw.as_bytes();
        if !(2..=10).contains(&bytes.len()) {
            return Err(DocketError::Validation(format!(
                "project key must be 2..=10 chars, got {raw:?}"
            )));
        }
        if !bytes[0].is_ascii_uppercase() {
            return Err(DocketError::Validation(format!(
                "project key must start with ASCII A-Z, got {raw:?}"
            )));
        }
        if !bytes[1..]
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            return Err(DocketError::Validation(format!(
                "project key must match ^[A-Z][A-Z0-9]{{1,9}}$, got {raw:?}"
            )));
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProjectKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for ProjectKey {
    type Err = DocketError;
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TicketId(String);

impl TicketId {
    pub fn parse(raw: &str) -> Result<Self> {
        let Some((key_part, seq_part)) = raw.split_once('-') else {
            return Err(DocketError::Validation(format!(
                "ticket id must be <KEY>-<n>, got {raw:?}"
            )));
        };
        let key = ProjectKey::parse(key_part)?;
        if seq_part.is_empty()
            || seq_part.starts_with('0')
            || !seq_part.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(DocketError::Validation(format!(
                "ticket sequence must be a positive integer without leading zeros, got {raw:?}"
            )));
        }
        let seq: u64 = seq_part
            .parse()
            .map_err(|_| DocketError::Validation(format!("invalid ticket seq in {raw:?}")))?;
        if seq == 0 {
            return Err(DocketError::Validation(format!(
                "ticket sequence must be >= 1, got {raw:?}"
            )));
        }
        Ok(Self(format!("{key}-{seq}")))
    }

    pub fn from_parts(project: &ProjectKey, seq: u64) -> Result<Self> {
        if seq == 0 {
            return Err(DocketError::Validation("ticket seq must be >= 1".into()));
        }
        Ok(Self(format!("{project}-{seq}")))
    }

    pub fn project_key(&self) -> ProjectKey {
        let (k, _) = self.0.split_once('-').unwrap_or((&self.0, "1"));
        ProjectKey(k.to_owned())
    }

    pub fn seq(&self) -> u64 {
        self.0
            .split_once('-')
            .and_then(|(_, n)| n.parse().ok())
            .unwrap_or(0)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TicketId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for TicketId {
    type Err = DocketError;
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BadgeId(String);

impl BadgeId {
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.len() > 128
            || trimmed.bytes().any(|b| b.is_ascii_control())
        {
            return Err(DocketError::Validation(format!(
                "invalid badge id: {raw:?}"
            )));
        }
        Ok(Self(trimmed.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for BadgeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
