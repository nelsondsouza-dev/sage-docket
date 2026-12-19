use rusqlite::{params, TransactionBehavior};
use serde_json::json;

use crate::error::{DocketError, Result};
use crate::machines;
use crate::types::{BadgeId, Ticket, TicketId, TicketState};

use super::{
    insert_event, load_project_life, load_ticket, lock_conn, ticket_payload, update_state,
};

impl crate::store::DocketStore {
    /// Wide by design: the ops dispatcher forwards the caller's lease, live-claim
    /// limit, stream fence and owner override in one atomic call.
    #[expect(
        clippy::too_many_arguments,
        reason = "atomic claim needs lease, limit, stream fence and owner override together"
    )]
    pub fn claim_ticket(
        &self,
        actor: &BadgeId,
        id: &TicketId,
        lease_ms: i64,
        max_live: Option<u32>,
        stream_seq: i64,
        owner_override: bool,
        now: i64,
    ) -> Result<Ticket> {
        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ticket = load_ticket(&tx, id)?;

        let life = load_project_life(&tx, &ticket.project)?;
        if life != "active" {
            return Err(DocketError::Conflict(format!(
                "project {} is archived",
                ticket.project
            )));
        }

        if !owner_override {
            if let Some(target) = &ticket.assignee {
                if target != actor {
                    return Err(DocketError::Forbidden(format!(
                        "ticket assigned to {target}, cannot be claimed by {actor}"
                    )));
                }
            }
        }

        let is_own_live = matches!(
            &ticket.state,
            TicketState::Claimed(claim) if &claim.holder == actor && claim.until > now
        );

        if !owner_override && !is_own_live {
            if let Some(limit) = max_live {
                let live_count: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM tickets WHERE claim_holder = ?1 AND claim_until > ?2",
                    params![actor.as_str(), now],
                    |row| row.get(0),
                )?;
                if live_count >= i64::from(limit) {
                    return Err(DocketError::Conflict("max_live claims reached".into()));
                }
            }
        }

        let new_state =
            machines::apply_claim(&ticket.state, actor.clone(), now, lease_ms, stream_seq)?;
        update_state(&tx, id, &new_state, now)?;
        ticket.state = new_state;
        ticket.updated_at = now;

        let payload = ticket_payload(&ticket)?;
        let event = insert_event(&tx, id, now, actor, "ticket.claimed", &payload)?;
        tx.commit()?;
        self.emit_event(&event);
        Ok(ticket)
    }

    pub fn renew_ticket(
        &self,
        actor: &BadgeId,
        id: &TicketId,
        epoch: Option<u64>,
        lease_ms: i64,
        now: i64,
    ) -> Result<Ticket> {
        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ticket = load_ticket(&tx, id)?;
        let new_state = machines::apply_renew(&ticket.state, actor, epoch, now, lease_ms)?;
        update_state(&tx, id, &new_state, now)?;
        ticket.state = new_state;
        ticket.updated_at = now;

        let payload = ticket_payload(&ticket)?;
        let event = insert_event(&tx, id, now, actor, "ticket.renewed", &payload)?;
        tx.commit()?;
        self.emit_event(&event);
        Ok(ticket)
    }

    pub fn release_ticket(
        &self,
        actor: &BadgeId,
        id: &TicketId,
        epoch: Option<u64>,
        now: i64,
    ) -> Result<Ticket> {
        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ticket = load_ticket(&tx, id)?;
        let new_state = machines::apply_release(&ticket.state, actor, epoch, now)?;
        update_state(&tx, id, &new_state, now)?;
        ticket.state = new_state;
        ticket.updated_at = now;

        let payload = ticket_payload(&ticket)?;
        let event = insert_event(&tx, id, now, actor, "ticket.released", &payload)?;
        tx.commit()?;
        self.emit_event(&event);
        Ok(ticket)
    }

    pub fn submit_ticket(
        &self,
        actor: &BadgeId,
        id: &TicketId,
        epoch: Option<u64>,
        build_id: Option<String>,
        now: i64,
    ) -> Result<Ticket> {
        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ticket = load_ticket(&tx, id)?;
        let new_state = machines::apply_submit(&ticket.state, actor, epoch, now)?;
        if let Some(build) = build_id {
            ticket.build_id = Some(build);
        }
        update_state(&tx, id, &new_state, now)?;
        tx.execute(
            "UPDATE tickets SET build_id = ?2 WHERE id = ?1",
            params![id.as_str(), ticket.build_id],
        )?;
        ticket.state = new_state;
        ticket.updated_at = now;

        let payload = ticket_payload(&ticket)?;
        let event = insert_event(&tx, id, now, actor, "ticket.submitted", &payload)?;
        tx.commit()?;
        self.emit_event(&event);
        Ok(ticket)
    }

    pub fn accept_ticket(
        &self,
        actor: &BadgeId,
        id: &TicketId,
        owner_override: bool,
        now: i64,
    ) -> Result<Ticket> {
        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ticket = load_ticket(&tx, id)?;

        let submitter = match &ticket.state {
            TicketState::Review { submitter, .. } => submitter.clone(),
            other => {
                return Err(DocketError::Conflict(format!(
                    "cannot accept ticket in state {}",
                    other.kind_name()
                )))
            }
        };
        if !owner_override && &submitter == actor {
            return Err(DocketError::Forbidden(
                "no_self_review: submitter cannot accept own ticket unless Owner".into(),
            ));
        }

        let (new_state, _) = machines::apply_accept(&ticket.state, actor.clone())?;
        update_state(&tx, id, &new_state, now)?;
        ticket.state = new_state;
        ticket.updated_at = now;

        let payload = ticket_payload(&ticket)?;
        let mut events = vec![insert_event(
            &tx,
            id,
            now,
            actor,
            "ticket.accepted",
            &payload,
        )?];

        let dependents: Vec<String> = {
            let mut stmt = tx.prepare("SELECT blocked FROM deps WHERE blocker = ?1")?;
            let rows = stmt.query_map(params![id.as_str()], |row| row.get::<_, String>(0))?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };
        for raw in dependents {
            let dependent_id = TicketId::parse(&raw)?;
            let mut dependent = load_ticket(&tx, &dependent_id)?;
            let resolved = machines::apply_dep_resolved(&dependent.state)?;
            update_state(&tx, &dependent_id, &resolved, now)?;
            dependent.state = resolved;
            dependent.updated_at = now;
            let dep_payload = json!({ "blocker": id.as_str() });
            events.push(insert_event(
                &tx,
                &dependent_id,
                now,
                actor,
                "ticket.dep_resolved",
                &dep_payload,
            )?);
        }

        tx.commit()?;
        for event in &events {
            self.emit_event(event);
        }
        Ok(ticket)
    }

    pub fn send_back_ticket(
        &self,
        actor: &BadgeId,
        id: &TicketId,
        reason: String,
        owner_override: bool,
        now: i64,
    ) -> Result<Ticket> {
        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ticket = load_ticket(&tx, id)?;

        let submitter = match &ticket.state {
            TicketState::Review { submitter, .. } => submitter.clone(),
            other => {
                return Err(DocketError::Conflict(format!(
                    "cannot send_back ticket in state {}",
                    other.kind_name()
                )))
            }
        };
        if !owner_override && &submitter == actor {
            return Err(DocketError::Forbidden(
                "no_self_review: submitter cannot send back own ticket unless Owner".into(),
            ));
        }

        let (new_state, _) = machines::apply_send_back(&ticket.state)?;
        update_state(&tx, id, &new_state, now)?;
        ticket.state = new_state;
        ticket.updated_at = now;

        let mut payload_map = serde_json::Map::new();
        payload_map.insert("reason".to_owned(), serde_json::Value::String(reason));
        payload_map.insert("ticket".to_owned(), serde_json::to_value(&ticket)?);
        let payload = serde_json::Value::Object(payload_map);
        let event = insert_event(&tx, id, now, actor, "ticket.sent_back", &payload)?;
        tx.commit()?;
        self.emit_event(&event);
        Ok(ticket)
    }

    pub fn sweep_expired_claims(&self, now: i64) -> Result<Vec<TicketId>> {
        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM tickets WHERE claim_until IS NOT NULL AND claim_until <= ?1 \
                 ORDER BY id ASC",
            )?;
            let rows = stmt.query_map(params![now], |row| row.get::<_, String>(0))?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };

        let mut expired = Vec::new();
        let mut events = Vec::new();
        for raw in ids {
            let id = TicketId::parse(&raw)?;
            let mut ticket = load_ticket(&tx, &id)?;
            if let Some(new_state) = machines::apply_expire(&ticket.state, now) {
                update_state(&tx, &id, &new_state, now)?;
                ticket.state = new_state;
                ticket.updated_at = now;
                let payload = ticket_payload(&ticket)?;
                events.push(insert_event(
                    &tx,
                    &id,
                    now,
                    &ticket.created_by,
                    "ticket.claim_expired",
                    &payload,
                )?);
                expired.push(id);
            }
        }

        tx.commit()?;
        for event in &events {
            self.emit_event(event);
        }
        Ok(expired)
    }

    pub fn revoke_claims_for_badge(
        &self,
        actor: &BadgeId,
        badge: &BadgeId,
        event_seq: i64,
        reason: &str,
        now: i64,
    ) -> Result<Vec<TicketId>> {
        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ids: Vec<String> = {
            let mut stmt =
                tx.prepare("SELECT id FROM tickets WHERE claim_holder = ?1 ORDER BY id ASC")?;
            let rows = stmt.query_map(params![badge.as_str()], |row| row.get::<_, String>(0))?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };

        let mut revoked = Vec::new();
        let mut events = Vec::new();
        for raw in ids {
            let id = TicketId::parse(&raw)?;
            let mut ticket = load_ticket(&tx, &id)?;
            if let Some(new_state) = machines::apply_revoke(&ticket.state, event_seq) {
                update_state(&tx, &id, &new_state, now)?;
                ticket.state = new_state;
                ticket.updated_at = now;
                let payload = json!({
                    "badge": badge.as_str(),
                    "event_seq": event_seq,
                    "reason": reason,
                });
                events.push(insert_event(
                    &tx,
                    &id,
                    now,
                    actor,
                    "ticket.claim_revoked",
                    &payload,
                )?);
                revoked.push(id);
            }
        }

        tx.commit()?;
        for event in &events {
            self.emit_event(event);
        }
        Ok(revoked)
    }
}
