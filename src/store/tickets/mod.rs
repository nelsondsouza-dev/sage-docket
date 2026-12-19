mod claims;
mod file;
mod flow;
mod links;
mod queries;

use std::sync::MutexGuard;

use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::error::{DocketError, Result};
use crate::store::DocketStore;
use crate::types::{
    BadgeId, Priority, ProjectKey, Ticket, TicketEvent, TicketId, TicketState, MAX_PAGE_LIMIT,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileTicketInput {
    pub project: ProjectKey,
    pub title: String,
    pub description: String,
    pub plan: String,
    pub priority: Priority,
    pub labels: Vec<String>,
    pub assignee: Option<BadgeId>,
    pub sprint: Option<String>,
    pub commit: bool,
    pub blockers: Vec<TicketId>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ListFilter {
    pub project: Option<ProjectKey>,
    pub state: Option<String>,
    pub holder: Option<BadgeId>,
    pub assignee: Option<BadgeId>,
    pub sprint: Option<String>,
    pub label: Option<String>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

pub(super) const TICKET_COLUMNS: &str =
    "id, project, seq, title, description, plan, priority, labels_json, \
     state_json, assignee, sprint, build_id, created_by, created_at, updated_at";

pub(super) const TICKET_COLUMNS_QUALIFIED: &str =
    "t.id, t.project, t.seq, t.title, t.description, t.plan, \
     t.priority, t.labels_json, t.state_json, t.assignee, t.sprint, t.build_id, t.created_by, \
     t.created_at, t.updated_at";

pub(super) const EVENT_COLUMNS: &str = "seq, ticket, at, actor, kind, payload_json";

pub(super) fn lock_conn(store: &DocketStore) -> Result<MutexGuard<'_, Connection>> {
    store
        .conn
        .lock()
        .map_err(|_| DocketError::Conflict("store lock poisoned".into()))
}

pub(super) fn to_i64(value: usize) -> Result<i64> {
    i64::try_from(value).map_err(|_| DocketError::Validation("integer overflow".into()))
}

pub(super) fn page_limit(limit: usize) -> usize {
    limit.min(MAX_PAGE_LIMIT)
}

pub(super) fn row_to_ticket(row: &rusqlite::Row<'_>) -> rusqlite::Result<Ticket> {
    row_to_ticket_inner(row).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(err))
    })
}

pub(super) fn row_to_ticket_inner(row: &rusqlite::Row<'_>) -> Result<Ticket> {
    let id_raw: String = row.get(0)?;
    let project_raw: String = row.get(1)?;
    let seq_raw: i64 = row.get(2)?;
    let priority_raw: i64 = row.get(6)?;
    let labels_raw: String = row.get(7)?;
    let state_raw: String = row.get(8)?;
    let assignee_raw: Option<String> = row.get(9)?;
    let sprint: Option<String> = row.get(10)?;
    let build_id: Option<String> = row.get(11)?;
    let created_by_raw: String = row.get(12)?;

    let project = ProjectKey::parse(&project_raw)?;
    let id = TicketId::parse(&id_raw)?;
    let seq = u64::try_from(seq_raw)
        .map_err(|_| DocketError::Validation(format!("invalid ticket seq {seq_raw}")))?;
    let priority_u8 = u8::try_from(priority_raw)
        .map_err(|_| DocketError::Validation(format!("invalid priority {priority_raw}")))?;
    let priority = Priority::from_u8(priority_u8)?;
    let labels: Vec<String> = serde_json::from_str(&labels_raw)?;
    let state: TicketState = serde_json::from_str(&state_raw)?;
    let assignee = assignee_raw.map(|raw| BadgeId::parse(&raw)).transpose()?;
    let created_by = BadgeId::parse(&created_by_raw)?;

    Ok(Ticket {
        id,
        project,
        seq,
        title: row.get(3)?,
        description: row.get(4)?,
        plan: row.get(5)?,
        priority,
        labels,
        state,
        assignee,
        sprint,
        build_id,
        created_by,
        created_at: row.get(13)?,
        updated_at: row.get(14)?,
    })
}

pub(super) fn row_to_event(row: &rusqlite::Row<'_>) -> rusqlite::Result<TicketEvent> {
    row_to_event_inner(row).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(err))
    })
}

pub(super) fn row_to_event_inner(row: &rusqlite::Row<'_>) -> Result<TicketEvent> {
    let ticket_raw: String = row.get(1)?;
    let actor_raw: String = row.get(3)?;
    let payload_raw: String = row.get(5)?;
    Ok(TicketEvent {
        seq: row.get(0)?,
        ticket: TicketId::parse(&ticket_raw)?,
        at: row.get(2)?,
        actor: BadgeId::parse(&actor_raw)?,
        kind: row.get(4)?,
        payload: serde_json::from_str(&payload_raw)?,
    })
}

pub(super) fn load_ticket(conn: &Connection, id: &TicketId) -> Result<Ticket> {
    conn.query_row(
        &format!("SELECT {TICKET_COLUMNS} FROM tickets WHERE id = ?1"),
        params![id.as_str()],
        row_to_ticket,
    )
    .optional()?
    .ok_or_else(|| DocketError::NotFound(format!("ticket {id}")))
}

pub(super) fn count_open_blockers(conn: &Connection, id: &TicketId) -> Result<u32> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM deps d JOIN tickets t ON t.id = d.blocker \
         WHERE d.blocked = ?1 AND t.state_kind NOT IN ('done', 'cancelled')",
        params![id.as_str()],
        |row| row.get(0),
    )?;
    u32::try_from(count).map_err(|_| DocketError::Conflict("too many open blockers".into()))
}

pub(super) fn load_project_life(conn: &Connection, key: &ProjectKey) -> Result<String> {
    conn.query_row(
        "SELECT life FROM projects WHERE key = ?1",
        params![key.as_str()],
        |row| row.get(0),
    )
    .optional()?
    .ok_or_else(|| DocketError::NotFound(format!("project {key}")))
}

pub(super) fn resolve_open_sprint(
    conn: &Connection,
    project: &ProjectKey,
    value: &str,
) -> Result<String> {
    conn.query_row(
        "SELECT id FROM sprints WHERE project = ?1 AND (id = ?2 OR name = ?2) \
         AND life IN ('planned', 'active')",
        params![project.as_str(), value],
        |row| row.get::<_, String>(0),
    )
    .optional()?
    .ok_or_else(|| {
        DocketError::NotFound(format!(
            "sprint {value} not found or not open in project {project}"
        ))
    })
}

pub(super) fn resolve_plan_sprint(
    conn: &Connection,
    project: &ProjectKey,
    value: &str,
) -> Result<String> {
    let found: Option<(String, String)> = conn
        .query_row(
            "SELECT id, life FROM sprints WHERE project = ?1 AND (id = ?2 OR name = ?2)",
            params![project.as_str(), value],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (id, life) = found.ok_or_else(|| {
        DocketError::NotFound(format!("sprint {value} not found in project {project}"))
    })?;
    if life == "closed" || life == "dropped" {
        return Err(DocketError::Conflict(format!(
            "sprint {value} is {life} and cannot accept tickets"
        )));
    }
    Ok(id)
}

pub(super) fn insert_event(
    tx: &Transaction<'_>,
    ticket: &TicketId,
    at: i64,
    actor: &BadgeId,
    kind: &str,
    payload: &JsonValue,
) -> Result<TicketEvent> {
    let payload_json = serde_json::to_string(payload)?;
    tx.execute(
        "INSERT INTO events (ticket, at, actor, kind, payload_json) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![ticket.as_str(), at, actor.as_str(), kind, payload_json],
    )?;
    Ok(TicketEvent {
        seq: tx.last_insert_rowid(),
        ticket: ticket.clone(),
        at,
        actor: actor.clone(),
        kind: kind.to_owned(),
        payload: payload.clone(),
    })
}

pub(super) fn ticket_payload(ticket: &Ticket) -> Result<JsonValue> {
    Ok(serde_json::to_value(ticket)?)
}

pub(super) fn update_state(
    tx: &Transaction<'_>,
    id: &TicketId,
    state: &TicketState,
    now: i64,
) -> Result<()> {
    let state_json = serde_json::to_string(state)?;
    tx.execute(
        "UPDATE tickets SET state_json = ?2, updated_at = ?3 WHERE id = ?1",
        params![id.as_str(), state_json, now],
    )?;
    Ok(())
}

pub(super) fn ensure_mutable(ticket: &Ticket) -> Result<()> {
    if matches!(
        ticket.state,
        TicketState::Done { .. } | TicketState::Cancelled { .. }
    ) {
        return Err(DocketError::Conflict(format!(
            "cannot update ticket in state {}",
            ticket.state.kind_name()
        )));
    }
    Ok(())
}

pub(super) fn ensure_live_claim(ticket: &Ticket, actor: &BadgeId, now: i64) -> Result<()> {
    match &ticket.state {
        TicketState::Claimed(claim) if &claim.holder == actor && claim.until > now => Ok(()),
        _ => Err(DocketError::Conflict(
            "caller does not hold a live claim on this ticket".into(),
        )),
    }
}

pub(super) fn constraint_conflict(err: rusqlite::Error, message: &str) -> DocketError {
    if matches!(
        err.sqlite_error_code(),
        Some(rusqlite::ErrorCode::ConstraintViolation)
    ) {
        DocketError::Conflict(message.to_owned())
    } else {
        DocketError::Sqlite(err)
    }
}

pub(super) fn collect_tickets(
    conn: &Connection,
    sql: &str,
    values: &[Value],
) -> Result<Vec<Ticket>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params_from_iter(values.iter()), row_to_ticket)?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(DocketError::from)
}

#[cfg(test)]
#[path = "../tickets_tests.rs"]
mod tests;
