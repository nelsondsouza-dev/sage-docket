use rusqlite::params;
use rusqlite::types::Value;
use rusqlite::OptionalExtension;

use crate::error::{DocketError, Result};
use crate::types::{
    BadgeId, ProjectKey, Ticket, TicketEvent, TicketId, DEFAULT_PAGE_LIMIT, MAX_PAGE_LIMIT,
};

use super::{
    collect_tickets, load_ticket, lock_conn, page_limit, row_to_event, to_i64, ListFilter,
    EVENT_COLUMNS, TICKET_COLUMNS, TICKET_COLUMNS_QUALIFIED,
};

impl crate::store::DocketStore {
    pub fn get_ticket(&self, id: &TicketId) -> Result<Ticket> {
        let guard = lock_conn(self)?;
        load_ticket(&guard, id)
    }

    pub fn list_tickets(&self, filter: ListFilter) -> Result<Vec<Ticket>> {
        let ListFilter {
            project,
            state,
            holder,
            assignee,
            sprint,
            label,
            limit,
            offset,
        } = filter;
        let limit = limit.unwrap_or(DEFAULT_PAGE_LIMIT).min(MAX_PAGE_LIMIT);
        let offset = offset.unwrap_or(0);
        let mut sql = format!("SELECT {TICKET_COLUMNS} FROM tickets WHERE 1 = 1");
        let mut values: Vec<Value> = Vec::new();

        if let Some(project) = &project {
            sql.push_str(" AND project = ?");
            values.push(Value::Text(project.as_str().to_owned()));
        }
        if let Some(state) = &state {
            sql.push_str(" AND state_kind = ?");
            values.push(Value::Text(state.clone()));
        }
        if let Some(holder) = &holder {
            sql.push_str(" AND claim_holder = ?");
            values.push(Value::Text(holder.as_str().to_owned()));
        }
        if let Some(assignee) = &assignee {
            sql.push_str(" AND assignee = ?");
            values.push(Value::Text(assignee.as_str().to_owned()));
        }
        if let Some(sprint) = &sprint {
            sql.push_str(" AND (sprint = ? OR sprint IN (SELECT id FROM sprints WHERE name = ?))");
            values.push(Value::Text(sprint.clone()));
            values.push(Value::Text(sprint.clone()));
        }
        if let Some(label) = &label {
            sql.push_str(
                " AND EXISTS (SELECT 1 FROM json_each(tickets.labels_json) WHERE value = ?)",
            );
            values.push(Value::Text(label.trim().to_ascii_lowercase()));
        }
        sql.push_str(" ORDER BY seq ASC LIMIT ? OFFSET ?");
        values.push(Value::Integer(to_i64(limit)?));
        values.push(Value::Integer(to_i64(offset)?));

        let guard = lock_conn(self)?;
        collect_tickets(&guard, &sql, &values)
    }

    pub fn ready_queue(
        &self,
        project: &ProjectKey,
        assignee: Option<&BadgeId>,
        limit: usize,
    ) -> Result<Vec<Ticket>> {
        let limit = page_limit(limit);
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut sql = format!(
            "SELECT {TICKET_COLUMNS} FROM tickets WHERE project = ? AND state_kind = 'ready'"
        );
        let mut values = vec![Value::Text(project.as_str().to_owned())];
        if let Some(assignee) = assignee {
            sql.push_str(" AND (assignee IS NULL OR assignee = ?)");
            values.push(Value::Text(assignee.as_str().to_owned()));
        }
        sql.push_str(
            " ORDER BY (CASE WHEN priority = 0 THEN 5 ELSE priority END) ASC, seq ASC LIMIT ?",
        );
        values.push(Value::Integer(to_i64(limit)?));

        let guard = lock_conn(self)?;
        collect_tickets(&guard, &sql, &values)
    }

    pub fn needs_for(&self, badge: &BadgeId, limit: usize) -> Result<Vec<Ticket>> {
        let limit = page_limit(limit);
        if limit == 0 {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT {TICKET_COLUMNS} FROM (
                SELECT {TICKET_COLUMNS} FROM tickets WHERE claim_holder = ?1
                UNION ALL
                SELECT {TICKET_COLUMNS} FROM tickets WHERE state_kind = 'review' \
                    AND json_extract(state_json, '$.submitter') <> ?1
             )
             ORDER BY seq ASC LIMIT ?2"
        );
        let values = vec![
            Value::Text(badge.as_str().to_owned()),
            Value::Integer(to_i64(limit)?),
        ];
        let guard = lock_conn(self)?;
        collect_tickets(&guard, &sql, &values)
    }

    pub fn search_tickets(
        &self,
        query: &str,
        project: Option<&ProjectKey>,
        limit: usize,
    ) -> Result<Vec<Ticket>> {
        let Some(fts_query) = sanitize_fts(query) else {
            return Ok(Vec::new());
        };
        let limit = page_limit(limit);
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut sql = format!(
            "SELECT {TICKET_COLUMNS_QUALIFIED} FROM tickets t JOIN tickets_fts \
             ON tickets_fts.rowid = t.rowid WHERE tickets_fts MATCH ?"
        );
        let mut values = vec![Value::Text(fts_query)];
        if let Some(project) = project {
            sql.push_str(" AND t.project = ?");
            values.push(Value::Text(project.as_str().to_owned()));
        }
        sql.push_str(" ORDER BY t.seq ASC LIMIT ?");
        values.push(Value::Integer(to_i64(limit)?));

        let guard = lock_conn(self)?;
        collect_tickets(&guard, &sql, &values)
    }

    pub fn ticket_history(&self, id: &TicketId, limit: usize) -> Result<Vec<TicketEvent>> {
        let limit = page_limit(limit);
        let guard = lock_conn(self)?;
        let exists: Option<i64> = guard
            .query_row(
                "SELECT 1 FROM tickets WHERE id = ?1",
                params![id.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(DocketError::NotFound(format!("ticket {id}")));
        }
        let mut stmt = guard.prepare_cached(&format!(
            "SELECT {EVENT_COLUMNS} FROM events WHERE ticket = ?1 ORDER BY seq ASC LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![id.as_str(), to_i64(limit)?], row_to_event)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DocketError::from)
    }

    pub fn events_after(&self, after_seq: i64, limit: usize) -> Result<Vec<TicketEvent>> {
        let limit = page_limit(limit);
        let guard = lock_conn(self)?;
        let mut stmt = guard.prepare_cached(&format!(
            "SELECT {EVENT_COLUMNS} FROM events WHERE seq > ?1 ORDER BY seq ASC LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![after_seq, to_i64(limit)?], row_to_event)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DocketError::from)
    }
}

fn sanitize_fts(raw: &str) -> Option<String> {
    let mut parts = Vec::new();
    for token in raw.split_whitespace() {
        let cleaned: String = token
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if !cleaned.chars().any(char::is_alphanumeric) {
            continue;
        }
        parts.push(format!("\"{}\"", cleaned.replace('"', "\"\"")));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" AND "))
    }
}
