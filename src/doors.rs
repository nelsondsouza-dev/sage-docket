use crate::error::{DocketError, Result};
use crate::types::{Audience, BadgeId, BadgeKind, Caller, Project, ProjectKey};

pub const SERVICE_NAME: &str = "docket";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Right {
    Read,
    File,
    Describe,
    Decide,
    Plan,
    Claim,
    Review,
    Administer,
}

impl Right {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::File => "file",
            Self::Describe => "describe",
            Self::Decide => "decide",
            Self::Plan => "plan",
            Self::Claim => "claim",
            Self::Review => "review",
            Self::Administer => "administer",
        }
    }
}

pub fn check_guest_wall(caller: &Caller, project: &Project) -> Result<()> {
    if caller.kind == BadgeKind::Visitor && project.audience != Audience::Guest {
        return Err(DocketError::GuestWall {
            audience: project.audience.as_str().to_owned(),
            badge: caller.badge.as_str().to_owned(),
        });
    }
    Ok(())
}

pub fn require_right(caller: &Caller, right: Right) -> Result<()> {
    require_right_on(caller, right, None)
}

pub fn require_global_right(caller: &Caller, right: Right) -> Result<()> {
    if caller.has_global_right(right.as_str()) {
        return Ok(());
    }
    Err(DocketError::DoorClosed {
        door: format!("{SERVICE_NAME}:{}", right.as_str()),
        detail: format!(
            "badge {} lacks global right {}",
            caller.badge,
            right.as_str()
        ),
    })
}

pub fn require_right_on(caller: &Caller, right: Right, project: Option<&ProjectKey>) -> Result<()> {
    if caller.has_right_on(right.as_str(), project) {
        return Ok(());
    }
    Err(DocketError::DoorClosed {
        door: format!("{SERVICE_NAME}:{}", right.as_str()),
        detail: format!("badge {} lacks right {}", caller.badge, right.as_str()),
    })
}

pub fn check_review_separation(caller: &Caller, submitter: &BadgeId) -> Result<()> {
    if caller.kind == BadgeKind::Owner {
        return Ok(());
    }
    if &caller.badge == submitter {
        return Err(DocketError::Forbidden(
            "no_self_review: submitter cannot review own ticket unless Owner".into(),
        ));
    }
    Ok(())
}

pub fn check_assignee_gate(caller: &Caller, assignee: Option<&BadgeId>) -> Result<()> {
    if caller.kind == BadgeKind::Owner {
        return Ok(());
    }
    if let Some(target) = assignee {
        if target != &caller.badge {
            return Err(DocketError::Forbidden(format!(
                "ticket assigned to {target}, cannot be claimed by {}",
                caller.badge
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "doors_tests.rs"]
mod tests;
