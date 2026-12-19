use std::collections::HashSet;

use rusqlite::{params, Transaction, TransactionBehavior};
use serde_json::{json, Value as JsonValue};

use crate::error::{DocketError, Result};
use crate::machines;
use crate::types::{BadgeId, Dependency, Relation, RelationKind, Ticket, TicketId, TicketState};

use super::{constraint_conflict, insert_event, load_ticket, lock_conn};

fn ensure_dep_target(blocked_ticket: &Ticket) -> Result<()> {
    if !matches!(
        blocked_ticket.state,
        TicketState::Backlog { .. } | TicketState::Blocked { .. } | TicketState::Ready { .. }
    ) {
        return Err(DocketError::Conflict(format!(
            "cannot add a blocker to ticket in state {}",
            blocked_ticket.state.kind_name()
        )));
    }
    Ok(())
}

fn ensure_dep_absent(tx: &Transaction<'_>, blocker: &TicketId, blocked: &TicketId) -> Result<()> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM deps WHERE blocker = ?1 AND blocked = ?2)",
        params![blocker.as_str(), blocked.as_str()],
        |row| row.get(0),
    )?;
    if exists {
        return Err(DocketError::Conflict(format!(
            "dependency {blocker} -> {blocked} already exists"
        )));
    }
    Ok(())
}

fn ensure_no_dep_cycle(tx: &Transaction<'_>, blocker: &TicketId, blocked: &TicketId) -> Result<()> {
    let mut visited: HashSet<String> = HashSet::new();
    visited.insert(blocker.as_str().to_owned());
    let mut stack = vec![blocker.as_str().to_owned()];
    while let Some(current) = stack.pop() {
        let upstream: Vec<String> = {
            let mut stmt = tx.prepare("SELECT blocker FROM deps WHERE blocked = ?1")?;
            let rows = stmt.query_map(params![current], |row| row.get::<_, String>(0))?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };
        for next in upstream {
            if next == blocked.as_str() {
                return Err(DocketError::Conflict("dependency cycle detected".into()));
            }
            if visited.insert(next.clone()) {
                stack.push(next);
            }
        }
    }
    Ok(())
}

fn insert_dep_row(
    tx: &Transaction<'_>,
    actor: &BadgeId,
    blocker: &TicketId,
    blocked: &TicketId,
    now: i64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO deps (blocker, blocked, created_by, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![blocker.as_str(), blocked.as_str(), actor.as_str(), now],
    )
    .map_err(|err| constraint_conflict(err, "dependency already exists"))?;
    Ok(())
}

fn block_and_payload(
    tx: &Transaction<'_>,
    blocker_ticket: &Ticket,
    blocked_ticket: &Ticket,
    now: i64,
) -> Result<JsonValue> {
    let mut payload = json!({
        "blocker": blocker_ticket.id.as_str(),
        "blocked": blocked_ticket.id.as_str(),
    });
    let blocker_is_open = !matches!(
        blocker_ticket.state,
        TicketState::Done { .. } | TicketState::Cancelled { .. }
    );
    if blocker_is_open {
        let new_state = machines::apply_add_blocker(&blocked_ticket.state)?;
        let state_json = serde_json::to_string(&new_state)?;
        tx.execute(
            "UPDATE tickets SET state_json = ?2, updated_at = ?3 WHERE id = ?1",
            params![blocked_ticket.id.as_str(), state_json, now],
        )?;
        payload["state"] = json!(new_state.kind_name());
    }
    Ok(payload)
}

fn ensure_relation_scope(
    from_ticket: &Ticket,
    to_ticket: &Ticket,
    kind: RelationKind,
) -> Result<()> {
    if kind == RelationKind::DuplicateOf && from_ticket.project != to_ticket.project {
        return Err(DocketError::Conflict(
            "duplicate_of requires tickets in the same project".into(),
        ));
    }
    Ok(())
}

fn ensure_no_parent_cycle(tx: &Transaction<'_>, from: &TicketId, to: &TicketId) -> Result<()> {
    let mut visited: HashSet<String> = HashSet::new();
    visited.insert(to.as_str().to_owned());
    let mut stack = vec![to.as_str().to_owned()];
    while let Some(current) = stack.pop() {
        let parents: Vec<String> = {
            let mut stmt =
                tx.prepare("SELECT to_id FROM relations WHERE from_id = ?1 AND kind = 'parent'")?;
            let rows = stmt.query_map(params![current], |row| row.get::<_, String>(0))?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };
        for next in parents {
            if next == from.as_str() {
                return Err(DocketError::Conflict(
                    "parent relation cycle detected".into(),
                ));
            }
            if visited.insert(next.clone()) {
                stack.push(next);
            }
        }
    }
    Ok(())
}

fn insert_relation_row(
    tx: &Transaction<'_>,
    actor: &BadgeId,
    from: &TicketId,
    kind: RelationKind,
    to: &TicketId,
    now: i64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO relations (from_id, kind, to_id, created_by, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            from.as_str(),
            kind.as_str(),
            to.as_str(),
            actor.as_str(),
            now
        ],
    )
    .map_err(|err| {
        constraint_conflict(
            err,
            "relation already exists or ticket already has a parent",
        )
    })?;
    Ok(())
}

impl crate::store::DocketStore {
    pub fn add_dep(
        &self,
        actor: &BadgeId,
        blocker: &TicketId,
        blocked: &TicketId,
        now: i64,
    ) -> Result<Dependency> {
        if blocker == blocked {
            return Err(DocketError::BadRequest(
                "a ticket cannot block itself".into(),
            ));
        }

        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let blocker_ticket = load_ticket(&tx, blocker)?;
        let blocked_ticket = load_ticket(&tx, blocked)?;
        ensure_dep_target(&blocked_ticket)?;
        ensure_dep_absent(&tx, blocker, blocked)?;
        ensure_no_dep_cycle(&tx, blocker, blocked)?;
        insert_dep_row(&tx, actor, blocker, blocked, now)?;

        let event_payload = block_and_payload(&tx, &blocker_ticket, &blocked_ticket, now)?;
        let event = insert_event(&tx, blocked, now, actor, "ticket.dep_added", &event_payload)?;
        tx.commit()?;
        self.emit_event(&event);

        Ok(Dependency {
            blocker: blocker.clone(),
            blocked: blocked.clone(),
            created_by: actor.clone(),
            created_at: now,
        })
    }

    pub fn add_relation(
        &self,
        actor: &BadgeId,
        from: &TicketId,
        kind: RelationKind,
        to: &TicketId,
        now: i64,
    ) -> Result<Relation> {
        if from == to {
            return Err(DocketError::Conflict(
                "a ticket cannot relate to itself".into(),
            ));
        }

        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let from_ticket = load_ticket(&tx, from)?;
        let to_ticket = load_ticket(&tx, to)?;
        ensure_relation_scope(&from_ticket, &to_ticket, kind)?;
        if kind == RelationKind::Parent {
            ensure_no_parent_cycle(&tx, from, to)?;
        }
        insert_relation_row(&tx, actor, from, kind, to, now)?;
        tx.commit()?;
        Ok(Relation {
            from: from.clone(),
            kind,
            to: to.clone(),
            created_by: actor.clone(),
            created_at: now,
        })
    }

    pub fn remove_relation(
        &self,
        _actor: &BadgeId,
        from: &TicketId,
        kind: RelationKind,
        to: &TicketId,
        _now: i64,
    ) -> Result<()> {
        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        load_ticket(&tx, from)?;
        load_ticket(&tx, to)?;
        tx.execute(
            "DELETE FROM relations WHERE from_id = ?1 AND kind = ?2 AND to_id = ?3",
            params![from.as_str(), kind.as_str(), to.as_str()],
        )?;
        tx.commit()?;
        Ok(())
    }
}
