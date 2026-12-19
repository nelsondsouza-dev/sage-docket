//! Read-side query operations: ready queue, caller's needs, full-text search.

use serde_json::{json, Value};

use crate::doors::{require_right, Right};
use crate::error::{DocketError, Result};
use crate::store::DocketStore;
use crate::types::{Caller, DEFAULT_PAGE_LIMIT};

use super::guards::{checked_project, visible_tickets};
use super::payload::{
    optional_badge, optional_project_key, required_project_key, required_str, usize_or_default,
};

pub(super) fn query_op(
    store: &DocketStore,
    caller: &Caller,
    op_name: &str,
    payload: &Value,
) -> Result<Value> {
    match op_name {
        "queue" => ready_queue(store, caller, payload),
        "needs" => needs(store, caller, payload),
        "search" => search(store, caller, payload),
        _ => Err(DocketError::NotFound(format!(
            "unknown operation: {op_name}"
        ))),
    }
}

fn ready_queue(store: &DocketStore, caller: &Caller, payload: &Value) -> Result<Value> {
    let project_key = required_project_key(payload, "project")?;
    let assignee = optional_badge(payload, "assignee")?;
    let limit = usize_or_default(payload, "limit", DEFAULT_PAGE_LIMIT)?;
    checked_project(store, caller, &project_key, Right::Read)?;
    let tickets = store.ready_queue(&project_key, assignee.as_ref(), limit)?;
    Ok(json!({ "tickets": tickets }))
}

fn needs(store: &DocketStore, caller: &Caller, payload: &Value) -> Result<Value> {
    let limit = usize_or_default(payload, "limit", DEFAULT_PAGE_LIMIT)?;
    require_right(caller, Right::Read)?;
    let tickets = store.needs_for(&caller.badge, limit)?;
    let tickets = visible_tickets(store, caller, tickets)?;
    Ok(json!({ "tickets": tickets }))
}

fn search(store: &DocketStore, caller: &Caller, payload: &Value) -> Result<Value> {
    let query = required_str(payload, "query")?;
    let project = optional_project_key(payload, "project")?;
    let limit = usize_or_default(payload, "limit", DEFAULT_PAGE_LIMIT)?;
    let tickets = match &project {
        Some(project_key) => {
            checked_project(store, caller, project_key, Right::Read)?;
            store.search_tickets(&query, project.as_ref(), limit)?
        }
        None => {
            require_right(caller, Right::Read)?;
            let tickets = store.search_tickets(&query, None, limit)?;
            visible_tickets(store, caller, tickets)?
        }
    };
    Ok(json!({ "tickets": tickets }))
}
