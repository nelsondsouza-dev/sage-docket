pub mod projects;
pub mod schema;
pub mod sprints;
pub mod tickets;

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use rusqlite::Connection;
use tokio::sync::broadcast;

use crate::error::{DocketError, Result};
use crate::types::TicketEvent;

#[derive(Clone)]
pub struct DocketStore {
    pub(crate) conn: Arc<Mutex<Connection>>,
    pub(crate) dispatch_lock: Arc<Mutex<()>>,
    pub(crate) stream_tx: broadcast::Sender<TicketEvent>,
}

impl DocketStore {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        Self::init_conn(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init_conn(conn)
    }

    fn init_conn(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "busy_timeout", 5_000)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.execute_batch(schema::SCHEMA_SQL)?;
        let (stream_tx, _) = broadcast::channel(512);
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            dispatch_lock: Arc::new(Mutex::new(())),
            stream_tx,
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<TicketEvent> {
        self.stream_tx.subscribe()
    }

    /// Lock the shared connection, mapping mutex poisoning to a domain error so
    /// callers never have to `unwrap` a poisoned lock.
    pub(crate) fn lock_conn(&self) -> Result<MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| DocketError::Conflict("store connection mutex poisoned".into()))
    }

    pub(crate) fn lock_dispatch(&self) -> Result<MutexGuard<'_, ()>> {
        self.dispatch_lock
            .lock()
            .map_err(|_| DocketError::Conflict("store dispatch mutex poisoned".into()))
    }

    /// Publish a ticket event on the live stream. Subscriber lag or absence is
    /// not an error: events are best-effort notifications.
    pub(crate) fn emit_event(&self, event: &TicketEvent) {
        let _ = self.stream_tx.send(event.clone());
    }

    /// Look up a stored idempotency receipt, returning `(request_hash, response_json)`.
    pub(crate) fn get_receipt(&self, command_id: &str) -> Result<Option<(String, String)>> {
        let conn = self.lock_conn()?;
        let mut stmt =
            conn.prepare("SELECT request_hash, response_json FROM receipts WHERE command_id = ?1")?;
        let mut rows = stmt.query([command_id])?;
        match rows.next()? {
            Some(row) => Ok(Some((row.get(0)?, row.get(1)?))),
            None => Ok(None),
        }
    }

    /// Persist an idempotency receipt. Replaying the same `command_id` leaves the
    /// first stored response untouched.
    pub(crate) fn save_receipt(
        &self,
        command_id: &str,
        op: &str,
        actor: &str,
        request_hash: &str,
        response_json: &str,
        created_at: i64,
    ) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO receipts (command_id, op, actor, request_hash, response_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(command_id) DO NOTHING",
            rusqlite::params![
                command_id,
                op,
                actor,
                request_hash,
                response_json,
                created_at
            ],
        )?;
        Ok(())
    }
}
