//! Ticket lifecycle operations: dependencies, promote/shelve/cancel, claim
//! leases, review decisions.

use serde_json::{json, Value};

use crate::doors::{check_guest_wall, require_right_on, Right};
use crate::error::{DocketError, Result};
use crate::store::DocketStore;
use crate::types::{BadgeKind, Caller, TicketId};

use super::guards::checked_ticket;
use super::payload::{
    i64_or_default, optional_str, optional_u64, required_str, required_ticket_id, str_or_default,
};

pub(super) fn ticket_flow_op(
    store: &DocketStore,
    caller: &Caller,
    op_name: &str,
    payload: &Value,
    now: i64,
) -> Result<Value> {
    if op_name == "dep-add" {
        return dep_add_op(store, caller, payload, now);
    }
    let id = required_ticket_id(payload, "id")?;
    match op_name {
        "promote" => promote_op(store, caller, &id, now),
        "shelve" => shelve_op(store, caller, &id, now),
        "cancel" => cancel_op(store, caller, &id, payload, now),
        "claim" => claim_op(store, caller, &id, payload, now),
        "renew" => renew_op(store, caller, &id, payload, now),
        "release" => release_op(store, caller, &id, payload, now),
        "submit" => submit_op(store, caller, &id, payload, now),
        "ticket-status" => ticket_status_op(store, caller, &id, payload, now),
        "build-link" => build_link_op(store, caller, &id, payload, now),
        "accept" => accept_op(store, caller, &id, now),
        "send-back" => send_back_op(store, caller, &id, payload, now),
        _ => Err(DocketError::NotFound(format!(
            "unknown operation: {op_name}"
        ))),
    }
}

fn dep_add_op(store: &DocketStore, caller: &Caller, payload: &Value, now: i64) -> Result<Value> {
    let blocker = required_ticket_id(payload, "blocker")?;
    let blocked = required_ticket_id(payload, "blocked")?;
    let blocker_ticket = store.get_ticket(&blocker)?;
    let blocked_ticket = store.get_ticket(&blocked)?;
    let blocker_project = store.get_project(&blocker_ticket.project)?;
    let blocked_project = store.get_project(&blocked_ticket.project)?;
    check_guest_wall(caller, &blocker_project)?;
    check_guest_wall(caller, &blocked_project)?;
    require_right_on(caller, Right::Read, Some(&blocker_ticket.project))?;
    require_right_on(caller, Right::Read, Some(&blocked_ticket.project))?;
    require_right_on(caller, Right::Plan, Some(&blocker_ticket.project))?;
    require_right_on(caller, Right::Plan, Some(&blocked_ticket.project))?;
    let dependency = store.add_dep(&caller.badge, &blocker, &blocked, now)?;
    Ok(serde_json::to_value(dependency)?)
}

fn promote_op(store: &DocketStore, caller: &Caller, id: &TicketId, now: i64) -> Result<Value> {
    let tickets = store.promote_ticket_for_caller(caller, id, now)?;
    // {tickets:[..]} plus the primary ticket's fields at top level,
    // so both `result.tickets[0]` and `result.id` are usable.
    match tickets.first() {
        Some(first) => {
            let first_value = serde_json::to_value(first)?;
            let mut merged = match first_value {
                Value::Object(fields) => fields,
                _ => serde_json::Map::new(),
            };
            merged.insert("tickets".to_owned(), serde_json::to_value(&tickets)?);
            Ok(Value::Object(merged))
        }
        None => Ok(json!({ "tickets": tickets })),
    }
}

fn shelve_op(store: &DocketStore, caller: &Caller, id: &TicketId, now: i64) -> Result<Value> {
    checked_ticket(store, caller, id, Right::Decide)?;
    let ticket = store.shelve_ticket(&caller.badge, id, now)?;
    Ok(serde_json::to_value(ticket)?)
}

fn cancel_op(
    store: &DocketStore,
    caller: &Caller,
    id: &TicketId,
    payload: &Value,
    now: i64,
) -> Result<Value> {
    let reason = str_or_default(payload, "reason", "")?;
    checked_ticket(store, caller, id, Right::Decide)?;
    let ticket = store.cancel_ticket(&caller.badge, id, reason, now)?;
    Ok(serde_json::to_value(ticket)?)
}

fn claim_op(
    store: &DocketStore,
    caller: &Caller,
    id: &TicketId,
    payload: &Value,
    now: i64,
) -> Result<Value> {
    let lease_ms = i64_or_default(payload, "lease_ms", 600_000)?;
    let (ticket, _project) = checked_ticket(store, caller, id, Right::Claim)?;
    let claimed = store.claim_ticket(
        &caller.badge,
        id,
        lease_ms,
        caller.claim_limit_on(&ticket.project),
        caller.current_stream_seq,
        caller.kind == BadgeKind::Owner,
        now,
    )?;
    Ok(serde_json::to_value(claimed)?)
}

fn renew_op(
    store: &DocketStore,
    caller: &Caller,
    id: &TicketId,
    payload: &Value,
    now: i64,
) -> Result<Value> {
    let epoch = optional_u64(payload, "epoch")?;
    let lease_ms = i64_or_default(payload, "lease_ms", 600_000)?;
    checked_ticket(store, caller, id, Right::Claim)?;
    let ticket = store.renew_ticket(&caller.badge, id, epoch, lease_ms, now)?;
    Ok(serde_json::to_value(ticket)?)
}

fn release_op(
    store: &DocketStore,
    caller: &Caller,
    id: &TicketId,
    payload: &Value,
    now: i64,
) -> Result<Value> {
    let epoch = optional_u64(payload, "epoch")?;
    checked_ticket(store, caller, id, Right::Claim)?;
    let ticket = store.release_ticket(&caller.badge, id, epoch, now)?;
    Ok(serde_json::to_value(ticket)?)
}

fn submit_op(
    store: &DocketStore,
    caller: &Caller,
    id: &TicketId,
    payload: &Value,
    now: i64,
) -> Result<Value> {
    let epoch = optional_u64(payload, "epoch")?;
    let build_id = match optional_str(payload, "build_id")? {
        Some(value) => Some(value),
        None => optional_str(payload, "build")?,
    };
    checked_ticket(store, caller, id, Right::Claim)?;
    let ticket = store.submit_ticket(&caller.badge, id, epoch, build_id, now)?;
    Ok(serde_json::to_value(ticket)?)
}

fn ticket_status_op(
    store: &DocketStore,
    caller: &Caller,
    id: &TicketId,
    payload: &Value,
    now: i64,
) -> Result<Value> {
    let note = required_str(payload, "note")?;
    checked_ticket(store, caller, id, Right::Claim)?;
    let event = store.update_ticket_status(&caller.badge, id, note.clone(), now)?;
    let mut value = serde_json::to_value(&event)?;
    if let Value::Object(map) = &mut value {
        map.insert("id".to_owned(), json!(id.as_str()));
        map.insert("note".to_owned(), json!(note));
    }
    Ok(value)
}

fn build_link_op(
    store: &DocketStore,
    caller: &Caller,
    id: &TicketId,
    payload: &Value,
    now: i64,
) -> Result<Value> {
    let build_id = required_str(payload, "build_id")?;
    checked_ticket(store, caller, id, Right::Claim)?;
    let ticket = store.link_build(&caller.badge, id, build_id, now)?;
    Ok(serde_json::to_value(ticket)?)
}

fn accept_op(store: &DocketStore, caller: &Caller, id: &TicketId, now: i64) -> Result<Value> {
    checked_ticket(store, caller, id, Right::Review)?;
    let ticket = store.accept_ticket(&caller.badge, id, caller.kind == BadgeKind::Owner, now)?;
    Ok(serde_json::to_value(ticket)?)
}

fn send_back_op(
    store: &DocketStore,
    caller: &Caller,
    id: &TicketId,
    payload: &Value,
    now: i64,
) -> Result<Value> {
    let reason = str_or_default(payload, "reason", "")?;
    checked_ticket(store, caller, id, Right::Review)?;
    let ticket = store.send_back_ticket(
        &caller.badge,
        id,
        reason,
        caller.kind == BadgeKind::Owner,
        now,
    )?;
    Ok(serde_json::to_value(ticket)?)
}
