use std::collections::{HashSet, VecDeque};

use rusqlite::{params, Transaction, TransactionBehavior};

use crate::doors::{check_guest_wall, require_right_on, Right};
use crate::error::{DocketError, Result};
use crate::machines;
use crate::store::projects::load_project;
use crate::types::{BadgeId, Caller, ProjectKey, Ticket, TicketEvent, TicketId, TicketState};

use super::{
    count_open_blockers, insert_event, load_ticket, lock_conn, ticket_payload, update_state,
};

fn promote_row(
    tx: &Transaction<'_>,
    actor: &BadgeId,
    target: &Ticket,
    now: i64,
    events: &mut Vec<TicketEvent>,
) -> Result<Ticket> {
    let open_deps = count_open_blockers(tx, &target.id)?;
    let new_state = machines::apply_promote(&target.state, open_deps)?;
    update_state(tx, &target.id, &new_state, now)?;
    let mut ticket = target.clone();
    ticket.state = new_state;
    ticket.updated_at = now;
    let payload = ticket_payload(&ticket)?;
    events.push(insert_event(
        tx,
        &ticket.id,
        now,
        actor,
        "ticket.promoted",
        &payload,
    )?);
    Ok(ticket)
}

fn parent_children(tx: &Transaction<'_>, parent: &TicketId) -> Result<Vec<String>> {
    let mut stmt =
        tx.prepare("SELECT from_id FROM relations WHERE to_id = ?1 AND kind = 'parent'")?;
    let rows = stmt.query_map(params![parent.as_str()], |row| row.get::<_, String>(0))?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(DocketError::from)
}

fn collect_descendants(tx: &Transaction<'_>, root_id: &TicketId) -> Result<Vec<Ticket>> {
    let mut visited: HashSet<String> = HashSet::new();
    visited.insert(root_id.as_str().to_owned());
    let mut queue: VecDeque<TicketId> = VecDeque::new();
    queue.push_back(root_id.clone());
    let mut descendants = Vec::new();
    while let Some(parent) = queue.pop_front() {
        for child_raw in parent_children(tx, &parent)? {
            let child_id = TicketId::parse(&child_raw)?;
            if !visited.insert(child_id.as_str().to_owned()) {
                continue;
            }
            let child = load_ticket(tx, &child_id)?;
            queue.push_back(child_id);
            descendants.push(child);
        }
    }
    Ok(descendants)
}

fn authorize_promote<'a>(
    tx: &Transaction<'_>,
    caller: &Caller,
    tickets: impl Iterator<Item = &'a Ticket>,
) -> Result<()> {
    let mut checked_projects: HashSet<ProjectKey> = HashSet::new();
    for ticket in tickets {
        if !checked_projects.insert(ticket.project.clone()) {
            continue;
        }
        let project = load_project(tx, &ticket.project)?.ok_or_else(|| {
            DocketError::NotFound(format!("project not found: {}", ticket.project))
        })?;
        check_guest_wall(caller, &project)?;
        require_right_on(caller, Right::Decide, Some(&ticket.project))?;
    }
    Ok(())
}

impl crate::store::DocketStore {
    pub fn promote_ticket(&self, actor: &BadgeId, id: &TicketId, now: i64) -> Result<Vec<Ticket>> {
        self.promote_ticket_impl(actor, None, id, now)
    }

    pub fn promote_ticket_for_caller(
        &self,
        caller: &Caller,
        id: &TicketId,
        now: i64,
    ) -> Result<Vec<Ticket>> {
        self.promote_ticket_impl(&caller.badge, Some(caller), id, now)
    }

    fn promote_ticket_impl(
        &self,
        actor: &BadgeId,
        caller: Option<&Caller>,
        id: &TicketId,
        now: i64,
    ) -> Result<Vec<Ticket>> {
        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let target = load_ticket(&tx, id)?;
        let descendants = collect_descendants(&tx, &target.id)?;
        if let Some(caller) = caller {
            authorize_promote(
                &tx,
                caller,
                std::iter::once(&target).chain(descendants.iter()),
            )?;
        }

        let mut events = Vec::new();
        let root = promote_row(&tx, actor, &target, now, &mut events)?;
        let mut promoted = vec![root];
        for child in descendants {
            if matches!(child.state, TicketState::Backlog { .. }) {
                promoted.push(promote_row(&tx, actor, &child, now, &mut events)?);
            }
        }

        tx.commit()?;
        for event in &events {
            self.emit_event(event);
        }
        Ok(promoted)
    }

    pub fn shelve_ticket(&self, actor: &BadgeId, id: &TicketId, now: i64) -> Result<Ticket> {
        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ticket = load_ticket(&tx, id)?;
        let new_state = machines::apply_shelve(&ticket.state)?;
        update_state(&tx, id, &new_state, now)?;
        ticket.state = new_state;
        ticket.updated_at = now;

        let payload = ticket_payload(&ticket)?;
        let event = insert_event(&tx, id, now, actor, "ticket.shelved", &payload)?;
        tx.commit()?;
        self.emit_event(&event);
        Ok(ticket)
    }

    pub fn cancel_ticket(
        &self,
        actor: &BadgeId,
        id: &TicketId,
        reason: String,
        now: i64,
    ) -> Result<Ticket> {
        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ticket = load_ticket(&tx, id)?;

        let open_dependents: i64 = tx.query_row(
            "SELECT COUNT(*) FROM deps d JOIN tickets t ON t.id = d.blocked \
             WHERE d.blocker = ?1 AND t.state_kind NOT IN ('done', 'cancelled')",
            params![id.as_str()],
            |row| row.get(0),
        )?;
        if open_dependents > 0 {
            return Err(DocketError::Conflict(format!(
                "cannot cancel {id}: {open_dependents} open dependent ticket(s)"
            )));
        }

        let new_state = machines::apply_cancel(&ticket.state, actor.clone(), reason)?;
        update_state(&tx, id, &new_state, now)?;
        ticket.state = new_state;
        ticket.updated_at = now;

        let payload = ticket_payload(&ticket)?;
        let event = insert_event(&tx, id, now, actor, "ticket.cancelled", &payload)?;
        tx.commit()?;
        self.emit_event(&event);
        Ok(ticket)
    }
}
