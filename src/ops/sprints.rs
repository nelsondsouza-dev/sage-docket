//! Sprint operations: plan, start, close, drop, list, show.

use serde_json::{json, Value};

use crate::doors::Right;
use crate::error::{DocketError, Result};
use crate::store::DocketStore;
use crate::types::Caller;

use super::guards::checked_project;
use super::payload::{required_project_key, required_str, str_or_default};

pub(super) fn sprint_op(
    store: &DocketStore,
    caller: &Caller,
    op_name: &str,
    payload: &Value,
    now: i64,
) -> Result<Value> {
    let project_key = required_project_key(payload, "project")?;
    let name = sprint_name(op_name, payload)?;
    match op_name {
        "sprint-plan" => {
            let goal = str_or_default(payload, "goal", "")?;
            checked_project(store, caller, &project_key, Right::Administer)?;
            let sprint = store.plan_sprint(&project_key, name, goal, now)?;
            Ok(serde_json::to_value(sprint)?)
        }
        "sprint-start" => {
            checked_project(store, caller, &project_key, Right::Administer)?;
            let sprint = store.start_sprint(&project_key, &name, now)?;
            Ok(serde_json::to_value(sprint)?)
        }
        "sprint-close" => {
            checked_project(store, caller, &project_key, Right::Administer)?;
            let sprint = store.close_sprint(&caller.badge, &project_key, &name, now)?;
            Ok(serde_json::to_value(sprint)?)
        }
        "sprint-drop" => {
            checked_project(store, caller, &project_key, Right::Administer)?;
            let sprint = store.drop_sprint(&project_key, &name)?;
            Ok(serde_json::to_value(sprint)?)
        }
        "sprint-list" => {
            checked_project(store, caller, &project_key, Right::Read)?;
            let sprints = store.list_sprints(&project_key)?;
            Ok(json!({ "sprints": sprints }))
        }
        "sprint-show" => {
            checked_project(store, caller, &project_key, Right::Read)?;
            let sprint = store.get_sprint(&project_key, &name)?;
            Ok(serde_json::to_value(sprint)?)
        }
        _ => Err(DocketError::NotFound(format!(
            "unknown operation: {op_name}"
        ))),
    }
}

fn sprint_name(op_name: &str, payload: &Value) -> Result<String> {
    if op_name == "sprint-list" {
        return Ok(String::new());
    }
    match required_str(payload, "name") {
        Ok(value) => Ok(value),
        Err(err) => match required_str(payload, "sprint") {
            Ok(value) => Ok(value),
            Err(_) => Err(err),
        },
    }
}
