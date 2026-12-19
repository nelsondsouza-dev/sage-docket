//! Project operations: create, list, show, archive.

use serde_json::{json, Value};

use crate::doors::{require_global_right, require_right, Right};
use crate::error::{DocketError, Result};
use crate::store::DocketStore;
use crate::types::{Audience, BadgeKind, Caller, Project};

use super::guards::checked_project;
use super::payload::{optional_life, required_project_key, required_str, str_or_default};

pub(super) fn project_op(
    store: &DocketStore,
    caller: &Caller,
    op_name: &str,
    payload: &Value,
    now: i64,
) -> Result<Value> {
    match op_name {
        "project-create" => create_project(store, caller, payload, now),
        "project-list" => list_projects(store, caller, payload),
        "project-show" => show_project(store, caller, payload),
        "project-archive" => archive_project(store, caller, payload, now),
        _ => Err(DocketError::NotFound(format!(
            "unknown operation: {op_name}"
        ))),
    }
}

fn create_project(
    store: &DocketStore,
    caller: &Caller,
    payload: &Value,
    now: i64,
) -> Result<Value> {
    require_global_right(caller, Right::Administer)?;
    let key = required_project_key(payload, "key")?;
    let slug = required_str(payload, "slug")?;
    let title = required_str(payload, "title")?;
    let audience = Audience::parse(&str_or_default(payload, "audience", "in_house")?)?;
    if caller.kind == BadgeKind::Visitor && audience != Audience::Guest {
        return Err(DocketError::GuestWall {
            audience: audience.as_str().to_owned(),
            badge: caller.badge.as_str().to_owned(),
        });
    }
    let project = store.create_project(key, slug, title, audience, now)?;
    Ok(serde_json::to_value(project)?)
}

fn list_projects(store: &DocketStore, caller: &Caller, payload: &Value) -> Result<Value> {
    require_right(caller, Right::Read)?;
    let projects = store.list_projects(optional_life(payload, "life")?)?;
    let projects: Vec<Project> = projects
        .into_iter()
        .filter(|project| {
            !(caller.kind == BadgeKind::Visitor && project.audience == Audience::InHouse)
                && caller.has_right_on(Right::Read.as_str(), Some(&project.key))
        })
        .collect();
    Ok(json!({ "projects": projects }))
}

fn show_project(store: &DocketStore, caller: &Caller, payload: &Value) -> Result<Value> {
    let key = required_project_key(payload, "key")?;
    let project = checked_project(store, caller, &key, Right::Read)?;
    Ok(serde_json::to_value(project)?)
}

fn archive_project(
    store: &DocketStore,
    caller: &Caller,
    payload: &Value,
    now: i64,
) -> Result<Value> {
    let key = required_project_key(payload, "key")?;
    checked_project(store, caller, &key, Right::Administer)?;
    let archived = store.archive_project(&key, now)?;
    Ok(serde_json::to_value(archived)?)
}
