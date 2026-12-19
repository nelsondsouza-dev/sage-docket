//! Typed extraction of operation payload fields from JSON values.

use serde_json::Value;

use crate::error::{DocketError, Result};
use crate::store::tickets::ListFilter;
use crate::types::{BadgeId, Priority, ProjectKey, ProjectLife, TicketId};

pub(super) fn missing(name: &str) -> DocketError {
    DocketError::BadRequest(format!("missing required field: {name}"))
}

pub(super) fn bad_field(name: &str) -> DocketError {
    DocketError::BadRequest(format!("invalid field: {name}"))
}

pub(super) fn required_str(payload: &Value, name: &str) -> Result<String> {
    match payload.get(name) {
        Some(Value::String(raw)) => Ok(raw.clone()),
        Some(_) => Err(bad_field(name)),
        None => Err(missing(name)),
    }
}

pub(super) fn optional_str(payload: &Value, name: &str) -> Result<Option<String>> {
    match payload.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => Ok(Some(raw.clone())),
        Some(_) => Err(bad_field(name)),
    }
}

pub(super) fn str_or_default(payload: &Value, name: &str, default: &str) -> Result<String> {
    match optional_str(payload, name)? {
        Some(raw) => Ok(raw),
        None => Ok(default.to_owned()),
    }
}

pub(super) fn nullable_str(payload: &Value, name: &str) -> Result<Option<Option<String>>> {
    match payload.get(name) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(raw)) => Ok(Some(Some(raw.clone()))),
        Some(_) => Err(bad_field(name)),
    }
}

pub(super) fn bool_or_default(payload: &Value, name: &str, default: bool) -> Result<bool> {
    match payload.get(name) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(bad_field(name)),
    }
}

pub(super) fn optional_u64(payload: &Value, name: &str) -> Result<Option<u64>> {
    match payload.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(value)) => value.as_u64().map(Some).ok_or_else(|| bad_field(name)),
        Some(Value::String(raw)) => raw
            .trim()
            .parse::<u64>()
            .map(Some)
            .map_err(|_| bad_field(name)),
        Some(_) => Err(bad_field(name)),
    }
}

pub(super) fn optional_usize(payload: &Value, name: &str) -> Result<Option<usize>> {
    match optional_u64(payload, name)? {
        Some(value) => usize::try_from(value)
            .map(Some)
            .map_err(|_| bad_field(name)),
        None => Ok(None),
    }
}

pub(super) fn usize_or_default(payload: &Value, name: &str, default: usize) -> Result<usize> {
    match optional_usize(payload, name)? {
        Some(value) => Ok(value),
        None => Ok(default),
    }
}

pub(super) fn i64_or_default(payload: &Value, name: &str, default: i64) -> Result<i64> {
    match payload.get(name) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Number(value)) => value.as_i64().ok_or_else(|| bad_field(name)),
        Some(Value::String(raw)) => raw.trim().parse::<i64>().map_err(|_| bad_field(name)),
        Some(_) => Err(bad_field(name)),
    }
}

pub(super) fn priority_or_none(payload: &Value, name: &str) -> Result<Option<Priority>> {
    match payload.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(value)) => {
            let raw = value.as_u64().ok_or_else(|| bad_field(name))?;
            let raw = u8::try_from(raw).map_err(|_| bad_field(name))?;
            Ok(Some(Priority::from_u8(raw)?))
        }
        Some(Value::String(raw)) => Ok(Some(Priority::parse(raw)?)),
        Some(_) => Err(bad_field(name)),
    }
}

pub(super) fn string_array(payload: &Value, name: &str) -> Result<Vec<String>> {
    match payload.get(name) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::String(raw) => Ok(raw.clone()),
                _ => Err(bad_field(name)),
            })
            .collect(),
        Some(_) => Err(bad_field(name)),
    }
}

pub(super) fn optional_string_array(payload: &Value, name: &str) -> Result<Option<Vec<String>>> {
    match payload.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(_)) => Ok(Some(string_array(payload, name)?)),
        Some(_) => Err(bad_field(name)),
    }
}

pub(super) fn ticket_id_array(payload: &Value, name: &str) -> Result<Vec<TicketId>> {
    string_array(payload, name)?
        .into_iter()
        .map(|raw| TicketId::parse(&raw))
        .collect()
}

pub(super) fn optional_badge(payload: &Value, name: &str) -> Result<Option<BadgeId>> {
    match optional_str(payload, name)? {
        Some(raw) => Ok(Some(BadgeId::parse(&raw)?)),
        None => Ok(None),
    }
}

pub(super) fn nullable_badge(payload: &Value, name: &str) -> Result<Option<Option<BadgeId>>> {
    match nullable_str(payload, name)? {
        Some(Some(raw)) => Ok(Some(Some(BadgeId::parse(&raw)?))),
        Some(None) => Ok(Some(None)),
        None => Ok(None),
    }
}

pub(super) fn required_project_key(payload: &Value, name: &str) -> Result<ProjectKey> {
    match required_str(payload, name) {
        Ok(raw) => ProjectKey::parse(&raw),
        Err(_) => {
            let fallback = if name == "key" { "project" } else { "key" };
            ProjectKey::parse(&required_str(payload, fallback)?)
        }
    }
}

pub(super) fn optional_project_key(payload: &Value, name: &str) -> Result<Option<ProjectKey>> {
    match optional_str(payload, name)? {
        Some(raw) => Ok(Some(ProjectKey::parse(&raw)?)),
        None => Ok(None),
    }
}

pub(super) fn required_ticket_id(payload: &Value, name: &str) -> Result<TicketId> {
    if payload.get(name).is_some() {
        return TicketId::parse(&required_str(payload, name)?);
    }
    let fallback = match name {
        "id" => Some("ticket_id"),
        "blocker" => Some("blocker_id"),
        "blocked" => Some("blocked_id"),
        "from" => Some("from_id"),
        "to" => Some("to_id"),
        _ => None,
    };
    match fallback {
        Some(field) if payload.get(field).is_some() => {
            TicketId::parse(&required_str(payload, field)?)
        }
        _ => TicketId::parse(&required_str(payload, name)?),
    }
}

pub(super) fn optional_life(payload: &Value, name: &str) -> Result<Option<ProjectLife>> {
    match optional_str(payload, name)? {
        Some(raw) => Ok(Some(ProjectLife::parse(&raw)?)),
        None => Ok(None),
    }
}

pub(super) fn parse_list_filter(payload: &Value) -> Result<ListFilter> {
    Ok(ListFilter {
        project: optional_project_key(payload, "project")?,
        state: optional_str(payload, "state")?,
        holder: optional_badge(payload, "holder")?,
        assignee: optional_badge(payload, "assignee")?,
        sprint: optional_str(payload, "sprint")?,
        label: optional_str(payload, "label")?,
        limit: optional_usize(payload, "limit")?,
        offset: optional_usize(payload, "offset")?,
    })
}
