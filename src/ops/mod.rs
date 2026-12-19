//! The docket operation table: dispatch, receipt idempotency, and routing to
//! the per-area handlers.

mod guards;
mod payload;
mod projects;
mod queries;
mod specs;
mod sprints;
mod ticket_flow;
mod tickets_core;

pub use specs::{find_op, OpSpec, OP_SPECS};

pub(crate) use guards::project_visible;

use serde_json::Value;

use crate::doors::Right;
use crate::error::{DocketError, Result};
use crate::store::DocketStore;
use crate::types::{Caller, MAX_JSON_OUTPUT_BYTES};

use projects::project_op;
use queries::query_op;
use sprints::sprint_op;
use ticket_flow::ticket_flow_op;
use tickets_core::ticket_core_op;

#[cfg(test)]
mod security_tests;
#[cfg(test)]
mod tests;

pub fn dispatch(
    store: &DocketStore,
    caller: &Caller,
    op_name: &str,
    payload: &Value,
    command_id: Option<&str>,
    now: i64,
) -> Result<Value> {
    let spec = find_op(op_name)
        .ok_or_else(|| DocketError::NotFound(format!("unknown operation: {op_name}")))?;
    let receipt_id = write_receipt_id(spec.right, command_id);
    let request_hash = request_hash(receipt_id, op_name, caller, payload)?;
    let _dispatch_guard = if receipt_id.is_some() {
        Some(store.lock_dispatch()?)
    } else {
        None
    };
    if let Some(replayed) = replay_receipt(store, receipt_id, request_hash.as_deref())? {
        return Ok(replayed);
    }

    let result = execute(store, caller, op_name, payload, now)?;
    let response_json = serde_json::to_string(&result)?;
    save_receipt(
        store,
        receipt_id,
        request_hash.as_deref(),
        op_name,
        caller,
        &response_json,
        now,
    )?;

    if response_json.len() > MAX_JSON_OUTPUT_BYTES {
        return Err(DocketError::TooLarge {
            limit: MAX_JSON_OUTPUT_BYTES,
            actual: response_json.len(),
        });
    }

    Ok(result)
}

fn write_receipt_id<'a>(right: &str, command_id: Option<&'a str>) -> Option<&'a str> {
    if right != Right::Read.as_str() {
        command_id.filter(|cid| !cid.is_empty())
    } else {
        None
    }
}

fn request_hash(
    receipt_id: Option<&str>,
    op_name: &str,
    caller: &Caller,
    payload: &Value,
) -> Result<Option<String>> {
    match receipt_id {
        Some(_) => Ok(Some(format!(
            "{op_name}:{}:{}",
            caller.badge.as_str(),
            serde_json::to_string(payload)?
        ))),
        None => Ok(None),
    }
}

fn replay_receipt(
    store: &DocketStore,
    receipt_id: Option<&str>,
    hash: Option<&str>,
) -> Result<Option<Value>> {
    let (cid, hash) = match (receipt_id, hash) {
        (Some(cid), Some(hash)) => (cid, hash),
        _ => return Ok(None),
    };
    let Some((previous_hash, previous_json)) = store.get_receipt(cid)? else {
        return Ok(None);
    };
    if previous_hash != hash {
        return Err(DocketError::Conflict(
            "command_id reused with different payload".into(),
        ));
    }
    let value: Value = serde_json::from_str(&previous_json)?;
    ensure_output_size(&value)?;
    Ok(Some(value))
}

fn save_receipt(
    store: &DocketStore,
    receipt_id: Option<&str>,
    hash: Option<&str>,
    op_name: &str,
    caller: &Caller,
    response_json: &str,
    now: i64,
) -> Result<()> {
    let (cid, hash) = match (receipt_id, hash) {
        (Some(cid), Some(hash)) => (cid, hash),
        _ => return Ok(()),
    };
    store.save_receipt(
        cid,
        op_name,
        caller.badge.as_str(),
        hash,
        response_json,
        now,
    )?;
    Ok(())
}

fn execute(
    store: &DocketStore,
    caller: &Caller,
    op_name: &str,
    payload: &Value,
    now: i64,
) -> Result<Value> {
    match op_name {
        "project-create" | "project-list" | "project-show" | "project-archive" => {
            project_op(store, caller, op_name, payload, now)
        }
        "ticket-file" | "ticket-show" | "ticket-list" | "ticket-history" | "ticket-describe"
        | "ticket-plan" | "ticket-decide" | "ticket-link" | "ticket-unlink" => {
            ticket_core_op(store, caller, op_name, payload, now)
        }
        "promote" | "shelve" | "cancel" | "dep-add" | "claim" | "renew" | "release" | "submit"
        | "ticket-status" | "build-link" | "accept" | "send-back" => {
            ticket_flow_op(store, caller, op_name, payload, now)
        }
        "sprint-plan" | "sprint-start" | "sprint-close" | "sprint-drop" | "sprint-list"
        | "sprint-show" => sprint_op(store, caller, op_name, payload, now),
        "queue" | "needs" | "search" => query_op(store, caller, op_name, payload),
        _ => Err(DocketError::NotFound(format!(
            "unknown operation: {op_name}"
        ))),
    }
}

fn ensure_output_size(value: &Value) -> Result<()> {
    let actual = serde_json::to_string(value)?.len();
    if actual > MAX_JSON_OUTPUT_BYTES {
        return Err(DocketError::TooLarge {
            limit: MAX_JSON_OUTPUT_BYTES,
            actual,
        });
    }
    Ok(())
}
