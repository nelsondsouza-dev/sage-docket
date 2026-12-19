use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::Value as JsonValue;

use crate::error::{DocketError, Result};
use crate::machines;
use crate::types::{
    normalize_labels, validate_text, validate_title, BadgeId, Priority, ProjectKey, Ticket,
    TicketEvent, TicketId,
};

use super::{
    ensure_live_claim, ensure_mutable, insert_event, load_project_life, load_ticket, lock_conn,
    resolve_open_sprint, resolve_plan_sprint, ticket_payload, FileTicketInput,
};

fn dedup_and_count_open(
    tx: &Transaction<'_>,
    blockers: Vec<TicketId>,
) -> Result<(Vec<TicketId>, u32)> {
    let mut deduped: Vec<TicketId> = Vec::new();
    for blocker in blockers {
        if !deduped.iter().any(|b| b == &blocker) {
            deduped.push(blocker);
        }
    }
    let mut open_deps: u32 = 0;
    for blocker in &deduped {
        let kind: Option<String> = tx
            .query_row(
                "SELECT state_kind FROM tickets WHERE id = ?1",
                params![blocker.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        let kind =
            kind.ok_or_else(|| DocketError::NotFound(format!("blocker ticket {blocker}")))?;
        if kind != "done" && kind != "cancelled" {
            open_deps = open_deps.saturating_add(1);
        }
    }
    Ok((deduped, open_deps))
}

fn allocate_seq(tx: &Transaction<'_>, project: &ProjectKey, now: i64) -> Result<(TicketId, u64)> {
    let current_seq: i64 = tx.query_row(
        "SELECT next_seq FROM projects WHERE key = ?1",
        params![project.as_str()],
        |row| row.get(0),
    )?;
    let next_seq = current_seq
        .checked_add(1)
        .ok_or_else(|| DocketError::Conflict("ticket sequence exhausted".into()))?;
    tx.execute(
        "UPDATE projects SET next_seq = ?2, updated_at = ?3 WHERE key = ?1",
        params![project.as_str(), next_seq, now],
    )?;
    let seq = u64::try_from(current_seq)
        .map_err(|_| DocketError::Validation("invalid ticket sequence".into()))?;
    Ok((TicketId::from_parts(project, seq)?, seq))
}

fn insert_ticket_row(tx: &Transaction<'_>, ticket: &Ticket) -> Result<()> {
    let labels_json = serde_json::to_string(&ticket.labels)?;
    let state_json = serde_json::to_string(&ticket.state)?;
    tx.execute(
        "INSERT INTO tickets (id, project, seq, title, description, plan, priority, \
         labels_json, state_json, assignee, sprint, build_id, created_by, created_at, \
         updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            ticket.id.as_str(),
            ticket.project.as_str(),
            i64::try_from(ticket.seq)
                .map_err(|_| DocketError::Validation("invalid ticket seq".into()))?,
            ticket.title,
            ticket.description,
            ticket.plan,
            i64::from(ticket.priority.as_u8()),
            labels_json,
            state_json,
            ticket.assignee.as_ref().map(BadgeId::as_str),
            ticket.sprint,
            ticket.build_id,
            ticket.created_by.as_str(),
            ticket.created_at,
            ticket.updated_at,
        ],
    )?;
    Ok(())
}

fn insert_file_deps(
    tx: &Transaction<'_>,
    blockers: &[TicketId],
    id: &TicketId,
    actor: &BadgeId,
    now: i64,
) -> Result<()> {
    for blocker in blockers {
        tx.execute(
            "INSERT INTO deps (blocker, blocked, created_by, created_at) \
             VALUES (?1, ?2, ?3, ?4)",
            params![blocker.as_str(), id.as_str(), actor.as_str(), now],
        )?;
    }
    Ok(())
}

impl crate::store::DocketStore {
    pub fn file_ticket(&self, actor: &BadgeId, input: FileTicketInput, now: i64) -> Result<Ticket> {
        validate_title(&input.title)?;
        validate_text("description", &input.description)?;
        validate_text("plan", &input.plan)?;
        let labels = normalize_labels(input.labels)?;
        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let life = load_project_life(&tx, &input.project)?;
        if life == "archived" {
            return Err(DocketError::Conflict(format!(
                "project {} is archived",
                input.project
            )));
        }
        let sprint = match &input.sprint {
            Some(value) => Some(resolve_open_sprint(&tx, &input.project, value)?),
            None => None,
        };
        let (blockers, open_deps) = dedup_and_count_open(&tx, input.blockers)?;
        let (id, seq) = allocate_seq(&tx, &input.project, now)?;
        let ticket = Ticket {
            id: id.clone(),
            project: input.project.clone(),
            seq,
            title: input.title,
            description: input.description,
            plan: input.plan,
            priority: input.priority,
            labels,
            state: machines::file_state(input.commit, open_deps),
            assignee: input.assignee,
            sprint,
            build_id: None,
            created_by: actor.clone(),
            created_at: now,
            updated_at: now,
        };
        insert_ticket_row(&tx, &ticket)?;
        insert_file_deps(&tx, &blockers, &id, actor, now)?;
        let payload = ticket_payload(&ticket)?;
        let event = insert_event(&tx, &id, now, actor, "ticket.filed", &payload)?;
        tx.commit()?;
        self.emit_event(&event);
        Ok(ticket)
    }

    pub fn describe_ticket(
        &self,
        actor: &BadgeId,
        id: &TicketId,
        title: Option<String>,
        description: Option<String>,
        labels: Option<Vec<String>>,
        now: i64,
    ) -> Result<Ticket> {
        if let Some(value) = &title {
            validate_title(value)?;
        }
        if let Some(value) = &description {
            validate_text("description", value)?;
        }
        let labels = labels.map(normalize_labels).transpose()?;

        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ticket = load_ticket(&tx, id)?;
        ensure_mutable(&ticket)?;

        if let Some(value) = title {
            ticket.title = value;
        }
        if let Some(value) = description {
            ticket.description = value;
        }
        if let Some(value) = labels {
            ticket.labels = value;
        }
        ticket.updated_at = now;
        let labels_json = serde_json::to_string(&ticket.labels)?;
        tx.execute(
            "UPDATE tickets SET title = ?2, description = ?3, labels_json = ?4, \
             updated_at = ?5 WHERE id = ?1",
            params![
                ticket.id.as_str(),
                ticket.title,
                ticket.description,
                labels_json,
                ticket.updated_at
            ],
        )?;

        let payload = ticket_payload(&ticket)?;
        let event = insert_event(&tx, id, now, actor, "ticket.described", &payload)?;
        tx.commit()?;
        self.emit_event(&event);
        Ok(ticket)
    }

    pub fn plan_ticket(
        &self,
        actor: &BadgeId,
        id: &TicketId,
        plan: Option<String>,
        priority: Option<Priority>,
        sprint: Option<Option<String>>,
        now: i64,
    ) -> Result<Ticket> {
        if let Some(value) = &plan {
            validate_text("plan", value)?;
        }

        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ticket = load_ticket(&tx, id)?;
        ensure_mutable(&ticket)?;

        if let Some(value) = plan {
            ticket.plan = value;
        }
        if let Some(value) = priority {
            ticket.priority = value;
        }
        if let Some(sprint) = sprint {
            ticket.sprint = match &sprint {
                Some(value) => Some(resolve_plan_sprint(&tx, &ticket.project, value)?),
                None => None,
            };
        }
        ticket.updated_at = now;
        tx.execute(
            "UPDATE tickets SET plan = ?2, priority = ?3, sprint = ?4, updated_at = ?5 \
             WHERE id = ?1",
            params![
                ticket.id.as_str(),
                ticket.plan,
                i64::from(ticket.priority.as_u8()),
                ticket.sprint,
                ticket.updated_at
            ],
        )?;

        let payload = ticket_payload(&ticket)?;
        let event = insert_event(&tx, id, now, actor, "ticket.planned", &payload)?;
        tx.commit()?;
        self.emit_event(&event);
        Ok(ticket)
    }

    pub fn decide_ticket(
        &self,
        actor: &BadgeId,
        id: &TicketId,
        assignee: Option<Option<BadgeId>>,
        now: i64,
    ) -> Result<Ticket> {
        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ticket = load_ticket(&tx, id)?;
        ensure_mutable(&ticket)?;

        if let Some(value) = assignee {
            ticket.assignee = value;
        }
        ticket.updated_at = now;
        tx.execute(
            "UPDATE tickets SET assignee = ?2, updated_at = ?3 WHERE id = ?1",
            params![
                ticket.id.as_str(),
                ticket.assignee.as_ref().map(BadgeId::as_str),
                ticket.updated_at
            ],
        )?;

        let payload = ticket_payload(&ticket)?;
        let event = insert_event(&tx, id, now, actor, "ticket.decided", &payload)?;
        tx.commit()?;
        self.emit_event(&event);
        Ok(ticket)
    }

    pub fn update_ticket_status(
        &self,
        actor: &BadgeId,
        id: &TicketId,
        note: String,
        now: i64,
    ) -> Result<TicketEvent> {
        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ticket = load_ticket(&tx, id)?;
        ensure_live_claim(&ticket, actor, now)?;
        tx.execute(
            "UPDATE tickets SET updated_at = ?2 WHERE id = ?1",
            params![id.as_str(), now],
        )?;
        let mut payload_map = serde_json::Map::new();
        payload_map.insert("note".to_owned(), JsonValue::String(note));
        let payload = JsonValue::Object(payload_map);
        let event = insert_event(&tx, id, now, actor, "ticket.status", &payload)?;
        tx.commit()?;
        self.emit_event(&event);
        Ok(event)
    }

    pub fn link_build(
        &self,
        actor: &BadgeId,
        id: &TicketId,
        build_id: String,
        now: i64,
    ) -> Result<Ticket> {
        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ticket = load_ticket(&tx, id)?;
        ensure_live_claim(&ticket, actor, now)?;
        ticket.build_id = Some(build_id);
        ticket.updated_at = now;
        tx.execute(
            "UPDATE tickets SET build_id = ?2, updated_at = ?3 WHERE id = ?1",
            params![id.as_str(), ticket.build_id, ticket.updated_at],
        )?;

        let payload = ticket_payload(&ticket)?;
        let event = insert_event(&tx, id, now, actor, "ticket.build_linked", &payload)?;
        tx.commit()?;
        self.emit_event(&event);
        Ok(ticket)
    }
}
