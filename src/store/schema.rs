pub const SCHEMA_SQL: &str = r#"
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS projects (
    key TEXT PRIMARY KEY,
    slug TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL,
    audience TEXT NOT NULL CHECK (audience IN ('in_house', 'guest')),
    life TEXT NOT NULL CHECK (life IN ('active', 'archived')),
    next_seq INTEGER NOT NULL DEFAULT 1 CHECK (next_seq >= 1),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS sprints (
    id TEXT PRIMARY KEY,
    project TEXT NOT NULL REFERENCES projects(key) ON DELETE RESTRICT,
    name TEXT NOT NULL,
    goal TEXT NOT NULL,
    life TEXT NOT NULL CHECK (life IN ('planned', 'active', 'closed', 'dropped')),
    started_at INTEGER,
    closed_at INTEGER,
    created_at INTEGER NOT NULL,
    UNIQUE (project, name)
) STRICT;

CREATE UNIQUE INDEX IF NOT EXISTS idx_sprints_one_active
    ON sprints(project)
    WHERE life = 'active';

CREATE TABLE IF NOT EXISTS tickets (
    id TEXT PRIMARY KEY,
    project TEXT NOT NULL REFERENCES projects(key) ON DELETE RESTRICT,
    seq INTEGER NOT NULL CHECK (seq >= 1),
    title TEXT NOT NULL,
    description TEXT NOT NULL,
    plan TEXT NOT NULL,
    priority INTEGER NOT NULL CHECK (priority BETWEEN 0 AND 4),
    labels_json TEXT NOT NULL,
    state_json TEXT NOT NULL,
    state_kind TEXT GENERATED ALWAYS AS (json_extract(state_json, '$.state')) VIRTUAL,
    claim_holder TEXT GENERATED ALWAYS AS (
        CASE
            WHEN json_extract(state_json, '$.state') = 'claimed'
            THEN json_extract(state_json, '$.holder')
            ELSE NULL
        END
    ) VIRTUAL,
    claim_until INTEGER GENERATED ALWAYS AS (
        CASE
            WHEN json_extract(state_json, '$.state') = 'claimed'
            THEN json_extract(state_json, '$.until')
            ELSE NULL
        END
    ) VIRTUAL,
    assignee TEXT,
    sprint TEXT REFERENCES sprints(id) ON DELETE RESTRICT,
    build_id TEXT,
    created_by TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (project, seq)
) STRICT;

CREATE INDEX IF NOT EXISTS idx_tickets_project_state ON tickets(project, state_kind, priority, seq);
CREATE INDEX IF NOT EXISTS idx_tickets_claim_holder ON tickets(claim_holder) WHERE claim_holder IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_tickets_sprint ON tickets(sprint) WHERE sprint IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_tickets_assignee ON tickets(assignee) WHERE assignee IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_tickets_review ON tickets(seq) WHERE state_kind = 'review';
CREATE INDEX IF NOT EXISTS idx_tickets_claim_until ON tickets(claim_until) WHERE claim_until IS NOT NULL;

CREATE VIRTUAL TABLE IF NOT EXISTS tickets_fts USING fts5(
    id UNINDEXED,
    project UNINDEXED,
    title,
    description,
    plan,
    labels,
    tokenize = 'unicode61'
);

CREATE TRIGGER IF NOT EXISTS tickets_ai AFTER INSERT ON tickets BEGIN
    INSERT INTO tickets_fts(rowid, id, project, title, description, plan, labels)
    VALUES (new.rowid, new.id, new.project, new.title, new.description, new.plan, new.labels_json);
END;

CREATE TRIGGER IF NOT EXISTS tickets_ad AFTER DELETE ON tickets BEGIN
    DELETE FROM tickets_fts WHERE rowid = old.rowid;
END;

CREATE TRIGGER IF NOT EXISTS tickets_au AFTER UPDATE ON tickets BEGIN
    DELETE FROM tickets_fts WHERE rowid = old.rowid;
    INSERT INTO tickets_fts(rowid, id, project, title, description, plan, labels)
    VALUES (new.rowid, new.id, new.project, new.title, new.description, new.plan, new.labels_json);
END;

CREATE TABLE IF NOT EXISTS deps (
    blocker TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
    blocked TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
    created_by TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (blocker, blocked),
    CHECK (blocker <> blocked)
) STRICT;

CREATE INDEX IF NOT EXISTS idx_deps_blocked ON deps(blocked);

CREATE TABLE IF NOT EXISTS relations (
    from_id TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('parent', 'related', 'duplicate_of')),
    to_id TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
    created_by TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (from_id, kind, to_id),
    CHECK (from_id <> to_id)
) STRICT;

CREATE UNIQUE INDEX IF NOT EXISTS idx_relations_one_parent
    ON relations(from_id)
    WHERE kind = 'parent';

CREATE INDEX IF NOT EXISTS idx_relations_to ON relations(to_id, kind);

CREATE TABLE IF NOT EXISTS events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    ticket TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
    at INTEGER NOT NULL,
    actor TEXT NOT NULL,
    kind TEXT NOT NULL,
    payload_json TEXT NOT NULL
) STRICT;

CREATE INDEX IF NOT EXISTS idx_events_ticket ON events(ticket, seq);

CREATE TABLE IF NOT EXISTS receipts (
    command_id TEXT PRIMARY KEY,
    op TEXT NOT NULL,
    actor TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    response_json TEXT NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;
"#;
