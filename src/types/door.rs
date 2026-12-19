use serde::{Deserialize, Serialize};

use super::{BadgeId, BadgeKind, ProjectKey};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DoorScope {
    All,
    Project { slug: String },
    Channel { slug: String },
}

impl DoorScope {
    pub fn matches_project(&self, project: Option<&ProjectKey>) -> bool {
        match self {
            Self::All => true,
            Self::Project { slug } => project.is_some_and(|k| k.as_str() == slug),
            Self::Channel { .. } => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocketDoorGrant {
    pub right: String,
    pub scope: DoorScope,
    pub max_live: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Caller {
    pub badge: BadgeId,
    pub handle: String,
    pub kind: BadgeKind,
    pub session_id: String,
    pub doors: Vec<DocketDoorGrant>,
    pub current_stream_seq: i64,
}

impl Caller {
    pub fn has_right(&self, right: &str) -> bool {
        self.has_right_on(right, None)
    }

    pub fn has_right_on(&self, right: &str, project: Option<&ProjectKey>) -> bool {
        matches!(self.kind, BadgeKind::Owner | BadgeKind::Chief)
            || self.doors.iter().any(|d| {
                d.right == right
                    && match project {
                        Some(p) => d.scope.matches_project(Some(p)),
                        None => matches!(d.scope, DoorScope::All | DoorScope::Project { .. }),
                    }
            })
    }

    pub fn has_global_right(&self, right: &str) -> bool {
        matches!(self.kind, BadgeKind::Owner | BadgeKind::Chief)
            || self
                .doors
                .iter()
                .any(|d| d.right == right && matches!(d.scope, DoorScope::All))
    }

    pub fn claim_limit(&self) -> Option<u32> {
        if matches!(self.kind, BadgeKind::Owner | BadgeKind::Chief) {
            return None;
        }
        self.doors
            .iter()
            .filter(|d| d.right == "claim")
            .filter_map(|d| d.max_live)
            .max()
    }

    pub fn claim_limit_on(&self, project: &ProjectKey) -> Option<u32> {
        if matches!(self.kind, BadgeKind::Owner | BadgeKind::Chief) {
            return None;
        }
        self.doors
            .iter()
            .filter(|d| d.right == "claim" && d.scope.matches_project(Some(project)))
            .filter_map(|d| d.max_live)
            .max()
    }
}
