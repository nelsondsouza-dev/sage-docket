//! Core ticket operations: file, show, list, history, describe, plan, decide,
//! link, unlink.

use serde_json::{json, Value};

use crate::doors::{check_guest_wall, require_right, require_right_on, Right};
use crate::error::{DocketError, Result};
use crate::store::tickets::FileTicketInput;
use crate::store::DocketStore;
use crate::types::{Caller, Priority, RelationKind, TicketId, DEFAULT_PAGE_LIMIT};

use super::guards::{checked_project, checked_ticket, visible_tickets};
use super::payload::{
    bool_or_default, nullable_badge, nullable_str, optional_badge, optional_str,
    optional_string_array, parse_list_filter, priority_or_none, required_project_key, required_str,
    required_ticket_id, str_or_default, string_array, ticket_id_array, usize_or_default,
};

pub(super) fn ticket_core_op(
    store: &DocketStore,
    caller: &Caller,
    op_name: &str,
    payload: &Value,
    now: i64,
) -> Result<Value> {
    match op_name {
        "ticket-file" => file_ticket(store, caller, payload, now),
        "ticket-show" => show_ticket(store, caller, payload),
        "ticket-list" => list_tickets(store, caller, payload),
        "ticket-history" => ticket_history(store, caller, payload),
        "ticket-describe" => describe_ticket(store, caller, payload, now),
        "ticket-plan" => plan_ticket(store, caller, payload, now),
        "ticket-decide" => decide_ticket(store, caller, payload, now),
        "ticket-link" | "ticket-unlink" => link_ticket(store, caller, op_name, payload, now),
        _ => Err(DocketError::NotFound(format!(
            "unknown operation: {op_name}"
        ))),
    }
}

fn file_ticket(store: &DocketStore, caller: &Caller, payload: &Value, now: i64) -> Result<Value> {
    let project_key = required_project_key(payload, "project")?;
    let title = required_str(payload, "title")?;
    let description = str_or_default(payload, "description", "")?;
    let plan = str_or_default(payload, "plan", "")?;
    let priority = match priority_or_none(payload, "priority")? {
        Some(priority) => priority,
        None => Priority::None,
    };
    let labels = string_array(payload, "labels")?;
    let assignee = optional_badge(payload, "assignee")?;
    let sprint = optional_str(payload, "sprint")?;
    let commit = bool_or_default(payload, "commit", false)?;
    let blockers = ticket_id_array(payload, "blockers")?;

    let project = store.get_project(&project_key)?;
    check_guest_wall(caller, &project)?;
    require_right_on(caller, Right::File, Some(&project.key))?;
    if commit {
        require_right_on(caller, Right::Decide, Some(&project.key))?;
    }
    for blocker_id in &blockers {
        require_blocker_readable(store, caller, blocker_id)?;
    }

    let input = FileTicketInput {
        project: project_key,
        title,
        description,
        plan,
        priority,
        labels,
        assignee,
        sprint,
        commit,
        blockers,
    };
    let ticket = store.file_ticket(&caller.badge, input, now)?;
    Ok(serde_json::to_value(ticket)?)
}

/// A blocker must be readable by the caller. An unknown id, a guest-wall block and a project the
/// caller holds no `read` on all give the same refusal, so filing a ticket can never reveal
/// whether a ticket exists in a project the caller cannot read.
fn require_blocker_readable(
    store: &DocketStore,
    caller: &Caller,
    blocker: &TicketId,
) -> Result<()> {
    checked_ticket(store, caller, blocker, Right::Read)
        .map(|_| ())
        .map_err(|_| DocketError::Validation("blocker ticket not found or not readable".into()))
}

fn show_ticket(store: &DocketStore, caller: &Caller, payload: &Value) -> Result<Value> {
    let id = required_ticket_id(payload, "id")?;
    let (ticket, _project) = checked_ticket(store, caller, &id, Right::Read)?;
    Ok(serde_json::to_value(ticket)?)
}

fn list_tickets(store: &DocketStore, caller: &Caller, payload: &Value) -> Result<Value> {
    let filter = parse_list_filter(payload)?;
    let tickets = match &filter.project {
        Some(project_key) => {
            checked_project(store, caller, project_key, Right::Read)?;
            store.list_tickets(filter)?
        }
        None => {
            require_right(caller, Right::Read)?;
            let tickets = store.list_tickets(filter)?;
            visible_tickets(store, caller, tickets)?
        }
    };
    Ok(json!({ "tickets": tickets }))
}

fn ticket_history(store: &DocketStore, caller: &Caller, payload: &Value) -> Result<Value> {
    let id = required_ticket_id(payload, "id")?;
    let limit = usize_or_default(payload, "limit", DEFAULT_PAGE_LIMIT)?;
    checked_ticket(store, caller, &id, Right::Read)?;
    let events = store.ticket_history(&id, limit)?;
    Ok(json!({ "events": events }))
}

fn describe_ticket(
    store: &DocketStore,
    caller: &Caller,
    payload: &Value,
    now: i64,
) -> Result<Value> {
    let id = required_ticket_id(payload, "id")?;
    let title = optional_str(payload, "title")?;
    let description = optional_str(payload, "description")?;
    let labels = optional_string_array(payload, "labels")?;
    checked_ticket(store, caller, &id, Right::Describe)?;
    let ticket = store.describe_ticket(&caller.badge, &id, title, description, labels, now)?;
    Ok(serde_json::to_value(ticket)?)
}

fn plan_ticket(store: &DocketStore, caller: &Caller, payload: &Value, now: i64) -> Result<Value> {
    let id = required_ticket_id(payload, "id")?;
    let plan = optional_str(payload, "plan")?;
    let priority = priority_or_none(payload, "priority")?;
    let sprint = nullable_str(payload, "sprint")?;
    checked_ticket(store, caller, &id, Right::Plan)?;
    let ticket = store.plan_ticket(&caller.badge, &id, plan, priority, sprint, now)?;
    Ok(serde_json::to_value(ticket)?)
}

fn decide_ticket(store: &DocketStore, caller: &Caller, payload: &Value, now: i64) -> Result<Value> {
    let id = required_ticket_id(payload, "id")?;
    let assignee = nullable_badge(payload, "assignee")?;
    checked_ticket(store, caller, &id, Right::Decide)?;
    let ticket = store.decide_ticket(&caller.badge, &id, assignee, now)?;
    Ok(serde_json::to_value(ticket)?)
}

fn link_ticket(
    store: &DocketStore,
    caller: &Caller,
    op_name: &str,
    payload: &Value,
    now: i64,
) -> Result<Value> {
    let from = required_ticket_id(payload, "from")?;
    let kind = RelationKind::parse(&required_str(payload, "kind")?)?;
    let to = required_ticket_id(payload, "to")?;

    let from_ticket = store.get_ticket(&from)?;
    let to_ticket = store.get_ticket(&to)?;
    let from_project = store.get_project(&from_ticket.project)?;
    let to_project = store.get_project(&to_ticket.project)?;
    check_guest_wall(caller, &from_project)?;
    check_guest_wall(caller, &to_project)?;
    require_right_on(caller, Right::Read, Some(&from_ticket.project))?;
    require_right_on(caller, Right::Read, Some(&to_ticket.project))?;
    require_right_on(caller, Right::Describe, Some(&from_ticket.project))?;
    require_right_on(caller, Right::Describe, Some(&to_ticket.project))?;

    if op_name == "ticket-unlink" {
        let kind_name = kind.as_str();
        store.remove_relation(&caller.badge, &from, kind, &to, now)?;
        Ok(json!({
            "from": from.as_str(),
            "kind": kind_name,
            "to": to.as_str(),
            "removed": true,
        }))
    } else {
        let relation = store.add_relation(&caller.badge, &from, kind, &to, now)?;
        Ok(serde_json::to_value(relation)?)
    }
}
