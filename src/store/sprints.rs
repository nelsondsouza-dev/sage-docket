use std::sync::MutexGuard;

use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::json;

use crate::error::{DocketError, Result};
use crate::store::DocketStore;
use crate::types::{BadgeId, ProjectKey, Sprint, SprintLife};

fn lock_conn(store: &DocketStore) -> Result<MutexGuard<'_, Connection>> {
    store
        .conn
        .lock()
        .map_err(|_| DocketError::Conflict("store lock poisoned".into()))
}

fn row_to_sprint(row: &rusqlite::Row<'_>) -> rusqlite::Result<Sprint> {
    row_to_sprint_inner(row).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(err))
    })
}

fn row_to_sprint_inner(row: &rusqlite::Row<'_>) -> Result<Sprint> {
    let project_raw: String = row.get(1)?;
    let life_raw: String = row.get(4)?;
    Ok(Sprint {
        id: row.get(0)?,
        project: ProjectKey::parse(&project_raw)?,
        name: row.get(2)?,
        goal: row.get(3)?,
        life: SprintLife::parse(&life_raw)?,
        started_at: row.get(5)?,
        closed_at: row.get(6)?,
        created_at: row.get(7)?,
    })
}

const SPRINT_COLUMNS: &str = "id, project, name, goal, life, started_at, closed_at, created_at";

fn load_sprint(conn: &Connection, project: &ProjectKey, name: &str) -> Result<Sprint> {
    conn.query_row(
        &format!(
            "SELECT {SPRINT_COLUMNS} FROM sprints WHERE project = ?1 AND (name = ?2 OR id = ?2)"
        ),
        params![project.as_str(), name],
        row_to_sprint,
    )
    .optional()?
    .ok_or_else(|| DocketError::NotFound(format!("sprint {name} in project {project}")))
}

fn sprint_id(project: &ProjectKey, name: &str) -> Result<String> {
    Ok(format!("{}-{}", project.as_str(), name))
}

fn insert_sprint_event(
    tx: &Transaction<'_>,
    ticket: &str,
    at: i64,
    actor: &BadgeId,
    kind: &str,
    payload: &serde_json::Value,
) -> Result<()> {
    tx.execute(
        "INSERT INTO events (ticket, at, actor, kind, payload_json) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            ticket,
            at,
            actor.as_str(),
            kind,
            serde_json::to_string(payload)?
        ],
    )?;
    Ok(())
}

impl DocketStore {
    pub fn plan_sprint(
        &self,
        project: &ProjectKey,
        name: String,
        goal: String,
        now: i64,
    ) -> Result<Sprint> {
        if name.trim().is_empty() {
            return Err(DocketError::Validation(
                "sprint name cannot be empty".into(),
            ));
        }
        if goal.len() > 16_384 {
            return Err(DocketError::Validation("sprint goal too large".into()));
        }

        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM projects WHERE key = ?1",
                params![project.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(DocketError::NotFound(format!("project {project}")));
        }

        let duplicate: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM sprints WHERE project = ?1 AND name = ?2",
                params![project.as_str(), name],
                |row| row.get(0),
            )
            .optional()?;
        if duplicate.is_some() {
            return Err(DocketError::Conflict(format!(
                "sprint {name} already exists in project {project}"
            )));
        }

        let id = sprint_id(project, &name)?;
        let existing_id: Option<String> = tx
            .query_row("SELECT id FROM sprints WHERE id = ?1", params![id], |row| {
                row.get(0)
            })
            .optional()?;
        if existing_id.is_some() {
            return Err(DocketError::Conflict(format!(
                "sprint id {id} already exists"
            )));
        }

        let name_value = rusqlite::types::Value::Text(name);
        let goal_value = rusqlite::types::Value::Text(goal);
        tx.execute(
            "INSERT INTO sprints (id, project, name, goal, life, started_at, closed_at, created_at) \
             VALUES (?1, ?2, ?3, ?4, 'planned', NULL, NULL, ?5)",
            params![id, project.as_str(), name_value, goal_value, now],
        )?;

        let result = load_sprint(&tx, project, &id)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn start_sprint(&self, project: &ProjectKey, name: &str, now: i64) -> Result<Sprint> {
        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let sprint = load_sprint(&tx, project, name)?;
        if sprint.life != SprintLife::Planned {
            return Err(DocketError::Conflict(format!(
                "cannot start sprint {name} in life {}",
                sprint.life.as_str()
            )));
        }
        tx.execute(
            "UPDATE sprints SET life = 'active', started_at = ?2 WHERE id = ?1",
            params![sprint.id, now],
        )
        .map_err(|err| {
            if matches!(
                err.sqlite_error_code(),
                Some(rusqlite::ErrorCode::ConstraintViolation)
            ) {
                DocketError::Conflict(format!("project {project} already has an active sprint"))
            } else {
                DocketError::Sqlite(err)
            }
        })?;
        let result = load_sprint(&tx, project, &sprint.id)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn close_sprint(
        &self,
        actor: &BadgeId,
        project: &ProjectKey,
        name: &str,
        now: i64,
    ) -> Result<Sprint> {
        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let sprint = load_sprint(&tx, project, name)?;
        if sprint.life != SprintLife::Active {
            return Err(DocketError::Conflict(format!(
                "cannot close sprint {name} in life {}",
                sprint.life.as_str()
            )));
        }

        let ticket_ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM tickets WHERE sprint = ?1 \
                 AND state_kind NOT IN ('done', 'cancelled') ORDER BY id ASC",
            )?;
            let rows = stmt.query_map(params![sprint.id], |row| row.get::<_, String>(0))?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };

        for ticket_id in &ticket_ids {
            tx.execute(
                "UPDATE tickets SET sprint = NULL, updated_at = ?2 WHERE id = ?1",
                params![ticket_id, now],
            )?;
        }

        let sprint_id = sprint.id.clone();
        tx.execute(
            "UPDATE sprints SET life = 'closed', closed_at = ?2 WHERE id = ?1",
            params![sprint_id, now],
        )?;
        let sprint = load_sprint(&tx, project, &sprint_id)?;

        let mut events = Vec::new();
        for ticket_id in &ticket_ids {
            let payload = json!({ "sprint": sprint.id, "name": sprint.name });
            insert_sprint_event(&tx, ticket_id, now, actor, "ticket.sprint_closed", &payload)?;
            events.push(crate::types::TicketEvent {
                seq: tx.last_insert_rowid(),
                ticket: crate::types::TicketId::parse(ticket_id)?,
                at: now,
                actor: actor.clone(),
                kind: "ticket.sprint_closed".to_owned(),
                payload,
            });
        }

        tx.commit()?;
        for event in &events {
            self.emit_event(event);
        }

        Ok(sprint)
    }

    pub fn drop_sprint(&self, project: &ProjectKey, name: &str) -> Result<Sprint> {
        let mut guard = lock_conn(self)?;
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let sprint = load_sprint(&tx, project, name)?;
        if sprint.life != SprintLife::Planned {
            return Err(DocketError::Conflict(format!(
                "cannot drop sprint {name} in life {}",
                sprint.life.as_str()
            )));
        }
        let ticket_count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM tickets WHERE sprint = ?1",
            params![sprint.id],
            |row| row.get(0),
        )?;
        if ticket_count > 0 {
            return Err(DocketError::Conflict(format!(
                "cannot drop sprint {name}: {ticket_count} ticket(s) reference it"
            )));
        }
        tx.execute(
            "UPDATE sprints SET life = 'dropped' WHERE id = ?1",
            params![sprint.id],
        )?;
        let result = load_sprint(&tx, project, &sprint.id)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn get_sprint(&self, project: &ProjectKey, name: &str) -> Result<Sprint> {
        let guard = lock_conn(self)?;
        load_sprint(&guard, project, name)
    }

    pub fn list_sprints(&self, project: &ProjectKey) -> Result<Vec<Sprint>> {
        let guard = lock_conn(self)?;
        let mut stmt = guard.prepare(&format!(
            "SELECT {SPRINT_COLUMNS} FROM sprints WHERE project = ?1 ORDER BY created_at ASC, name ASC"
        ))?;
        let rows = stmt.query_map(params![project.as_str()], row_to_sprint)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DocketError::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tickets::FileTicketInput;
    use crate::types::{Priority, TicketId, TicketState};

    fn ok<T>(result: Result<T>) -> T {
        match result {
            Ok(value) => value,
            Err(err) => panic!("unexpected error: {err}"),
        }
    }

    fn badge(raw: &str) -> BadgeId {
        ok(BadgeId::parse(raw))
    }

    fn pkey(raw: &str) -> ProjectKey {
        ok(ProjectKey::parse(raw))
    }

    fn ticket_id(raw: &str) -> TicketId {
        ok(TicketId::parse(raw))
    }

    fn setup() -> DocketStore {
        let store = ok(DocketStore::open_in_memory());
        {
            let guard = ok(lock_conn(&store));
            ok(guard
                .execute(
                    "INSERT INTO projects (key, slug, title, audience, life, next_seq, created_at, updated_at) \
                     VALUES ('AP', 'ap', 'Project AP', 'in_house', 'active', 1, 0, 0)",
                    [],
                )
                .map_err(DocketError::from));
        }
        store
    }

    fn input(sprint: Option<String>, commit: bool) -> FileTicketInput {
        FileTicketInput {
            project: pkey("AP"),
            title: "Sprint ticket".to_owned(),
            description: "details".to_owned(),
            plan: "plan".to_owned(),
            priority: Priority::Medium,
            labels: Vec::new(),
            assignee: None,
            sprint,
            commit,
            blockers: Vec::new(),
        }
    }

    fn file(
        store: &DocketStore,
        actor: &BadgeId,
        sprint: &Sprint,
        commit: bool,
    ) -> crate::types::Ticket {
        ok(store.file_ticket(actor, input(Some(sprint.id.clone()), commit), 1_000))
    }

    #[test]
    fn plan_get_list_and_start_lifecycle() {
        let store = setup();
        let alice = badge("alice");
        let project = pkey("AP");

        let sprint = ok(store.plan_sprint(&project, "S1".to_owned(), "goal one".to_owned(), 100));
        assert_eq!(sprint.life, SprintLife::Planned);
        assert_eq!(sprint.project, project);
        assert_eq!(sprint.name, "S1");
        assert_eq!(sprint.goal, "goal one");
        assert_eq!(sprint.started_at, None);
        assert_eq!(sprint.closed_at, None);

        let fetched = ok(store.get_sprint(&project, "S1"));
        assert_eq!(fetched, sprint);

        let listed = ok(store.list_sprints(&project));
        assert_eq!(listed.len(), 1);

        let started = ok(store.start_sprint(&project, "S1", 200));
        assert_eq!(started.life, SprintLife::Active);
        assert_eq!(started.started_at, Some(200));

        let second = ok(store.plan_sprint(&project, "S2".to_owned(), "goal two".to_owned(), 300));
        assert_eq!(second.life, SprintLife::Planned);
        assert!(matches!(
            store.start_sprint(&project, "S2", 400),
            Err(DocketError::Conflict(_))
        ));

        // S1 is active, so it cannot be started again.
        assert!(matches!(
            store.start_sprint(&project, "S1", 500),
            Err(DocketError::Conflict(_))
        ));
        assert!(matches!(
            store.get_sprint(&project, "missing"),
            Err(DocketError::NotFound(_))
        ));
        assert!(matches!(
            store.plan_sprint(&project, "S1".to_owned(), "dup".to_owned(), 600),
            Err(DocketError::Conflict(_))
        ));
        assert!(matches!(
            store.plan_sprint(&pkey("ZZ"), "Nope".to_owned(), "goal".to_owned(), 700),
            Err(DocketError::NotFound(_))
        ));

        let _ = alice;
    }

    #[test]
    fn close_clears_open_tickets_and_emits_events() {
        let store = setup();
        let alice = badge("alice");
        let reviewer = badge("reviewer");
        let project = pkey("AP");
        let sprint = ok(store.plan_sprint(&project, "S1".to_owned(), "goal".to_owned(), 100));
        ok(store.start_sprint(&project, "S1", 150));

        let open = file(&store, &alice, &sprint, true);
        let done = file(&store, &alice, &sprint, true);
        let cancelled = file(&store, &alice, &sprint, false);

        ok(store.claim_ticket(&alice, &done.id, 60_000, None, 1, false, 1_000));
        ok(store.submit_ticket(&alice, &done.id, None, None, 2_000));
        ok(store.accept_ticket(&reviewer, &done.id, false, 3_000));
        ok(store.cancel_ticket(&alice, &cancelled.id, "drop it".to_owned(), 3_100));

        let closed = ok(store.close_sprint(&alice, &project, "S1", 4_000));
        assert_eq!(closed.life, SprintLife::Closed);
        assert_eq!(closed.closed_at, Some(4_000));

        assert_eq!(ok(store.get_ticket(&open.id)).sprint, None);
        assert_eq!(
            ok(store.get_ticket(&done.id)).sprint.as_deref(),
            Some(sprint.id.as_str())
        );
        assert_eq!(
            ok(store.get_ticket(&cancelled.id)).sprint.as_deref(),
            Some(sprint.id.as_str())
        );

        let open_history = ok(store.ticket_history(&open.id, 50));
        assert!(open_history
            .iter()
            .any(|e| e.kind == "ticket.sprint_closed"));
        let done_history = ok(store.ticket_history(&done.id, 50));
        assert!(!done_history
            .iter()
            .any(|e| e.kind == "ticket.sprint_closed"));

        assert!(matches!(
            store.close_sprint(&alice, &project, "S1", 5_000),
            Err(DocketError::Conflict(_))
        ));
    }

    #[test]
    fn drop_only_empty_planned_sprints() {
        let store = setup();
        let alice = badge("alice");
        let project = pkey("AP");

        let planned = ok(store.plan_sprint(&project, "Empty".to_owned(), "goal".to_owned(), 100));
        let dropped = ok(store.drop_sprint(&project, "Empty"));
        assert_eq!(dropped.life, SprintLife::Dropped);
        assert_eq!(dropped.id, planned.id);
        assert!(matches!(
            store.start_sprint(&project, "Empty", 200),
            Err(DocketError::Conflict(_))
        ));

        let occupied =
            ok(store.plan_sprint(&project, "Occupied".to_owned(), "goal".to_owned(), 300));
        let _ticket = file(&store, &alice, &occupied, false);
        assert!(matches!(
            store.drop_sprint(&project, "Occupied"),
            Err(DocketError::Conflict(_))
        ));

        ok(store.start_sprint(&project, "Occupied", 400));
        assert!(matches!(
            store.drop_sprint(&project, "Occupied"),
            Err(DocketError::Conflict(_))
        ));

        let second = ok(store.plan_sprint(&project, "Second".to_owned(), "goal".to_owned(), 500));
        assert_eq!(second.life, SprintLife::Planned);
        assert!(matches!(
            store.close_sprint(&alice, &project, "Second", 600),
            Err(DocketError::Conflict(_))
        ));

        let _ = ticket_id("AP-1");
        let _ = TicketState::Backlog { last_epoch: 0 };
    }
}
