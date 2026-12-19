use rusqlite::{Connection, OptionalExtension, TransactionBehavior};

use crate::error::{DocketError, Result};
use crate::store::DocketStore;
use crate::types::{validate_slug, validate_title, Audience, Project, ProjectKey, ProjectLife};

const PROJECT_COLUMNS: &str = "key, slug, title, audience, life, created_at, updated_at";

impl DocketStore {
    pub fn create_project(
        &self,
        key: ProjectKey,
        slug: String,
        title: String,
        audience: Audience,
        now: i64,
    ) -> Result<Project> {
        validate_slug(&slug)?;
        validate_title(&title)?;

        let conn = self.lock_conn()?;

        let key_taken = conn
            .query_row(
                "SELECT 1 FROM projects WHERE key = ?1",
                [key.as_str()],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if key_taken {
            return Err(DocketError::Conflict(format!(
                "project key already exists: {key}"
            )));
        }

        let slug_taken = conn
            .query_row(
                "SELECT 1 FROM projects WHERE slug = ?1",
                [slug.as_str()],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if slug_taken {
            return Err(DocketError::Conflict(format!(
                "project slug already exists: {slug}"
            )));
        }

        let insert = conn.execute(
            "INSERT INTO projects (key, slug, title, audience, life, next_seq, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'active', 1, ?5, ?5)",
            rusqlite::params![key.as_str(), slug, title, audience.as_str(), now],
        );
        if let Err(err) = insert {
            if is_constraint_violation(&err) {
                return Err(DocketError::Conflict(format!(
                    "project key or slug already exists: {key}"
                )));
            }
            return Err(err.into());
        }

        Ok(Project {
            key,
            slug,
            title,
            audience,
            life: ProjectLife::Active,
            created_at: now,
            updated_at: now,
        })
    }

    pub fn get_project(&self, key: &ProjectKey) -> Result<Project> {
        let conn = self.lock_conn()?;
        load_project(&conn, key)?
            .ok_or_else(|| DocketError::NotFound(format!("project not found: {key}")))
    }

    pub fn list_projects(&self, life: Option<ProjectLife>) -> Result<Vec<Project>> {
        let conn = self.lock_conn()?;
        let sql = format!(
            "SELECT {PROJECT_COLUMNS} FROM projects \
             WHERE (?1 IS NULL OR life = ?1) \
             ORDER BY created_at ASC, key ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query([life.map(|life| life.as_str())])?;

        let mut projects = Vec::new();
        while let Some(row) = rows.next()? {
            projects.push(project_from_row(row)?);
        }
        Ok(projects)
    }

    pub fn archive_project(&self, key: &ProjectKey, now: i64) -> Result<Project> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let mut project = load_project(&tx, key)?
            .ok_or_else(|| DocketError::NotFound(format!("project not found: {key}")))?;

        let live_tickets: i64 = tx.query_row(
            "SELECT COUNT(*) FROM tickets
             WHERE project = ?1 AND state_kind IN ('claimed', 'review')",
            [key.as_str()],
            |row| row.get(0),
        )?;
        if live_tickets > 0 {
            return Err(DocketError::Conflict(format!(
                "project {key} has {live_tickets} ticket(s) claimed or under review"
            )));
        }

        tx.execute(
            "UPDATE projects SET life = 'archived', updated_at = ?2 WHERE key = ?1",
            rusqlite::params![key.as_str(), now],
        )?;
        tx.commit()?;

        project.life = ProjectLife::Archived;
        project.updated_at = now;
        Ok(project)
    }

    pub fn get_meta(&self, key: &str) -> Result<Option<String>> {
        let conn = self.lock_conn()?;
        let value = conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(value)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            rusqlite::params![key, value],
        )?;
        Ok(())
    }

    pub fn advance_meta_max(&self, key: &str, candidate: i64) -> Result<i64> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, CAST(?2 AS TEXT))
             ON CONFLICT(key) DO UPDATE SET
               value = CAST(MAX(CAST(meta.value AS INTEGER), ?2) AS TEXT)",
            rusqlite::params![key, candidate],
        )?;
        let current: i64 = conn.query_row(
            "SELECT CAST(value AS INTEGER) FROM meta WHERE key = ?1",
            [key],
            |row| row.get(0),
        )?;
        Ok(current)
    }
}

pub(crate) fn load_project(conn: &Connection, key: &ProjectKey) -> Result<Option<Project>> {
    let sql = format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE key = ?1");
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([key.as_str()])?;
    match rows.next()? {
        Some(row) => Ok(Some(project_from_row(row)?)),
        None => Ok(None),
    }
}

fn project_from_row(row: &rusqlite::Row<'_>) -> Result<Project> {
    let key: String = row.get(0)?;
    let slug: String = row.get(1)?;
    let title: String = row.get(2)?;
    let audience: String = row.get(3)?;
    let life: String = row.get(4)?;
    let created_at: i64 = row.get(5)?;
    let updated_at: i64 = row.get(6)?;

    Ok(Project {
        key: ProjectKey::parse(&key)?,
        slug,
        title,
        audience: Audience::parse(&audience)?,
        life: ProjectLife::parse(&life)?,
        created_at,
        updated_at,
    })
}

fn is_constraint_violation(err: &rusqlite::Error) -> bool {
    matches!(
        err,
        rusqlite::Error::SqliteFailure(inner, _)
            if inner.code == rusqlite::ErrorCode::ConstraintViolation
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(raw: &str) -> ProjectKey {
        match ProjectKey::parse(raw) {
            Ok(key) => key,
            Err(err) => panic!("invalid test project key {raw:?}: {err}"),
        }
    }

    fn create(
        store: &DocketStore,
        raw_key: &str,
        slug: &str,
        title: &str,
        now: i64,
    ) -> Result<Project> {
        store.create_project(
            key(raw_key),
            slug.to_owned(),
            title.to_owned(),
            Audience::InHouse,
            now,
        )
    }

    fn insert_ticket(
        store: &DocketStore,
        project: &ProjectKey,
        seq: u64,
        state_json: &str,
    ) -> Result<()> {
        let conn = store.lock_conn()?;
        conn.execute(
            "INSERT INTO tickets (
                 id, project, seq, title, description, plan, priority, labels_json,
                 state_json, created_by, created_at, updated_at
             ) VALUES (?1, ?2, ?3, 'ticket', '', '', 0, '[]', ?4, 'alice', 0, 0)",
            rusqlite::params![
                format!("{project}-{seq}"),
                project.as_str(),
                seq as i64,
                state_json,
            ],
        )?;
        Ok(())
    }

    #[test]
    fn create_and_get_project_roundtrips_fields() -> Result<()> {
        let store = DocketStore::open_in_memory()?;
        let created = create(&store, "ALPHA", "alpha", "Alpha Project", 100)?;

        assert_eq!(created.key, key("ALPHA"));
        assert_eq!(created.slug, "alpha");
        assert_eq!(created.title, "Alpha Project");
        assert_eq!(created.audience, Audience::InHouse);
        assert_eq!(created.life, ProjectLife::Active);
        assert_eq!(created.created_at, 100);
        assert_eq!(created.updated_at, 100);

        let fetched = store.get_project(&key("ALPHA"))?;
        assert_eq!(fetched, created);
        Ok(())
    }

    #[test]
    fn get_missing_project_is_not_found() -> Result<()> {
        let store = DocketStore::open_in_memory()?;
        match store.get_project(&key("NOPE")) {
            Err(DocketError::NotFound(_)) => Ok(()),
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    #[test]
    fn duplicate_key_or_slug_is_conflict() -> Result<()> {
        let store = DocketStore::open_in_memory()?;
        create(&store, "ALPHA", "alpha", "Alpha", 1)?;

        match store.create_project(
            key("ALPHA"),
            "alpha-two".into(),
            "Other".into(),
            Audience::InHouse,
            2,
        ) {
            Err(DocketError::Conflict(_)) => {}
            other => panic!("expected duplicate key conflict, got {other:?}"),
        }

        match store.create_project(
            key("BETA"),
            "alpha".into(),
            "Other".into(),
            Audience::InHouse,
            2,
        ) {
            Err(DocketError::Conflict(_)) => {}
            other => panic!("expected duplicate slug conflict, got {other:?}"),
        }

        assert_eq!(store.list_projects(None)?.len(), 1);
        Ok(())
    }

    #[test]
    fn list_projects_orders_and_filters_by_life() -> Result<()> {
        let store = DocketStore::open_in_memory()?;
        create(&store, "BETA", "beta", "Beta", 10)?;
        create(&store, "GAMMA", "gamma", "Gamma", 10)?;
        create(&store, "ALPHA", "alpha", "Alpha", 20)?;

        let archived = store.archive_project(&key("GAMMA"), 30)?;
        assert_eq!(archived.life, ProjectLife::Archived);
        assert_eq!(archived.updated_at, 30);

        let all: Vec<String> = store
            .list_projects(None)?
            .into_iter()
            .map(|project| project.key.to_string())
            .collect();
        assert_eq!(all, vec!["BETA", "GAMMA", "ALPHA"]);

        let active: Vec<String> = store
            .list_projects(Some(ProjectLife::Active))?
            .into_iter()
            .map(|project| project.key.to_string())
            .collect();
        assert_eq!(active, vec!["BETA", "ALPHA"]);

        let archived: Vec<String> = store
            .list_projects(Some(ProjectLife::Archived))?
            .into_iter()
            .map(|project| project.key.to_string())
            .collect();
        assert_eq!(archived, vec!["GAMMA"]);
        Ok(())
    }

    #[test]
    fn archive_refused_for_claimed_or_review_tickets() -> Result<()> {
        let store = DocketStore::open_in_memory()?;
        let cases = [
            (
                "CLM",
                "claimed-proj",
                r#"{"state":"claimed","holder":"bob","epoch":1,"until":999999,"badge_stream_seq":0}"#,
            ),
            (
                "REV",
                "review-proj",
                r#"{"state":"review","submitter":"bob","epoch":1}"#,
            ),
        ];

        for (raw_key, slug, state_json) in cases {
            create(&store, raw_key, slug, "Archive Test", 1)?;
            insert_ticket(&store, &key(raw_key), 1, state_json)?;

            match store.archive_project(&key(raw_key), 2) {
                Err(DocketError::Conflict(_)) => {}
                other => panic!("archive of {raw_key} should conflict, got {other:?}"),
            }
            assert_eq!(store.get_project(&key(raw_key))?.life, ProjectLife::Active);
        }
        Ok(())
    }

    #[test]
    fn archive_succeeds_for_idle_ticket_states() -> Result<()> {
        let store = DocketStore::open_in_memory()?;
        create(&store, "IDLE", "idle-proj", "Idle", 1)?;

        let states = [
            r#"{"state":"backlog","last_epoch":0}"#,
            r#"{"state":"ready","last_epoch":0}"#,
            r#"{"state":"blocked","waiting":1,"last_epoch":0}"#,
            r#"{"state":"done","accepted_by":"bob"}"#,
            r#"{"state":"cancelled","by":"bob","reason":"nope"}"#,
        ];
        for (index, state_json) in states.into_iter().enumerate() {
            insert_ticket(&store, &key("IDLE"), index as u64 + 1, state_json)?;
        }

        let archived = store.archive_project(&key("IDLE"), 50)?;
        assert_eq!(archived.life, ProjectLife::Archived);
        assert_eq!(archived.updated_at, 50);
        assert_eq!(store.get_project(&key("IDLE"))?.life, ProjectLife::Archived);

        let archived_again = store.archive_project(&key("IDLE"), 60)?;
        assert_eq!(archived_again.life, ProjectLife::Archived);
        assert_eq!(archived_again.updated_at, 60);
        Ok(())
    }

    #[test]
    fn meta_get_set_and_overwrite() -> Result<()> {
        let store = DocketStore::open_in_memory()?;
        assert_eq!(store.get_meta("schema_version")?, None);

        store.set_meta("schema_version", "1")?;
        assert_eq!(store.get_meta("schema_version")?, Some("1".to_owned()));

        store.set_meta("schema_version", "2")?;
        assert_eq!(store.get_meta("schema_version")?, Some("2".to_owned()));
        assert_eq!(store.get_meta("missing")?, None);
        Ok(())
    }

    #[test]
    fn receipts_save_and_get_are_idempotent() -> Result<()> {
        let store = DocketStore::open_in_memory()?;
        assert_eq!(store.get_receipt("cmd-1")?, None);

        store.save_receipt(
            "cmd-1",
            "project-create",
            "alice",
            "hash-1",
            r#"{"ok":true}"#,
            100,
        )?;
        assert_eq!(
            store.get_receipt("cmd-1")?,
            Some(("hash-1".to_owned(), r#"{"ok":true}"#.to_owned()))
        );

        store.save_receipt(
            "cmd-1",
            "project-create",
            "alice",
            "hash-2",
            r#"{"ok":false}"#,
            200,
        )?;
        assert_eq!(
            store.get_receipt("cmd-1")?,
            Some(("hash-1".to_owned(), r#"{"ok":true}"#.to_owned()))
        );
        Ok(())
    }
}
