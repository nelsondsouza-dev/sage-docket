# sage-docket

`sage-docket` is the standalone **Docket** work-tracker service described by ADR-0053. It tracks projects, tickets, dependencies, relations, sprints, queues, and an append-only ticket event log. The binary is `docket`; the library is `sage_docket`.

Every operation is authenticated against `sage-badge` (ADR-0054) **before** its payload is parsed, so the service fails closed when the badge office is unavailable. Authorization is field-level: eight rights (`read`, `file`, `describe`, `decide`, `plan`, `claim`, `review`, `administer`) can be scoped to projects, claim doors can bound live work with `max_live`, and a guest wall keeps `Visitor` badges out of in-house projects. A badge-stream consumer revokes claims on suspension, retirement, or claim-door revocation, freeing only claims recorded before the event.

## Architecture

```mermaid
%%{init: {"theme": "base", "themeVariables": {"fontFamily": "Berkeley Mono, JetBrains Mono, IBM Plex Mono, ui-monospace, Consolas, monospace", "primaryColor": "#fafaf7", "primaryTextColor": "#1a1a1a", "primaryBorderColor": "#1a1a1a", "lineColor": "#3a3a3a", "secondaryColor": "#efefe7", "tertiaryColor": "#e2e2da"}}}%%
flowchart LR
    CLI["docket CLI"] --> SERVER["axum server"]
    MCP["MCP stdio"] --> SERVER
    SERVER --> OPS["doors + 34 ops"]
    OPS --> DB["SQLite WAL"]
    SERVER --> BADGE["BadgeClient"]
    BADGE --> OFFICE["sage-badge"]
    POLL["stream poller"] --> BADGE
    POLL --> DB
```

- **One operation table, three transports.** HTTP (`POST /api/docket/v1/ops/{name}`), CLI (`docket op <name>`), and MCP share `ops::dispatch`.
- **Fenced claims.** Claims carry an epoch, a lease (`60_000..=86_400_000` ms), and a badge-stream sequence. Stale epochs are rejected; lapsed claims are taken over with `epoch + 1`.
- **Atomic cascades.** Review acceptance unblocks dependents in the same transaction; promoting a parent promotes backlog children; closing a sprint clears open assignments and emits one event per ticket.
- **Durable and replay-safe.** SQLite WAL with `STRICT` tables, FTS5 search, and idempotency receipts keyed by operation, actor, and payload hash.
- **Bounded.** 1 MiB request bodies, 32 KiB JSON output, pages of 50 (max 200), titles of 200 bytes, descriptions/plans of 16 KiB.

## Quick start

Build and inspect the canonical operation table:

```sh
cargo build --offline
cargo run --offline --quiet -- ops
```

Start the server with a fresh database:

```sh
cargo run --offline --quiet -- serve \
  --bind 127.0.0.1:4296 \
  --db /tmp/sage-docket/docket.db
```

Check health and the operation catalogue (both unauthenticated):

```sh
curl -sS http://127.0.0.1:4296/health
curl -sS http://127.0.0.1:4296/api/docket/v1/ops
```

Authenticated calls need a live badge session:

```sh
export SAGE_DOCKET_URL=http://127.0.0.1:4296
export SAGE_BADGE_URL=http://127.0.0.1:4295
export SAGE_DOCKET_SESSION_FILE=/path/to/session-file

docket op ticket-file --json '{"project":"AP","title":"First ticket","commit":false}'
```

The examples assume `docket` is on `PATH`. After `cargo build`, the binary is at `target/debug/docket`; add that directory to `PATH` or run operations as `cargo run --offline --quiet -- op ...`.

Run the verified test suites:

```sh
CARGO_BUILD_JOBS=1 cargo test --offline -- --test-threads=1
CARGO_BUILD_JOBS=1 cargo clippy --offline --all-targets -- -D warnings
cargo fmt --check
```

This revision passes 133 library unit tests and 5 end-to-end tests against the real `badge` binary. The end-to-end suite reads `SAGE_BADGE_BIN`; when unset it resolves `badge` from `PATH`.

## Docs

- [Documentation home](docs/index.md) — the four Diátaxis quadrants.
- [Knowledge map directory](docs/knowledge-map/) — the end-to-end summary and the four-view knowledge map.
- [End-to-end summary](docs/knowledge-map/sage-docket-summary.md) — architecture, flows, contracts, operations, audit findings.
- [Knowledge map](docs/knowledge-map/sage-docket-knowledge-map.md) — factual, procedural, and conceptual views.
- [Learn sage-docket](docs/tutorials/learn-sage-docket.md) — a repeatable clean-state tutorial.
- [CLI and HTTP API reference](docs/reference/cli-and-http-api.md) — exact routes, payloads, state machine, limits.
- [Architecture and invariants](docs/explanation/architecture-and-invariants.md) — design rationale and tradeoffs.

The behavioral contract is in [`SPEC.md`](SPEC.md). The crate declares `unsafe_code = "forbid"` and `unwrap_used = "deny"`; the library uses `thiserror`, while the CLI and MCP layers use `anyhow`.

## License & Attribution

Licensed under the [Apache License, Version 2.0](LICENSE) with mandatory
attribution preserved in [`NOTICE`](NOTICE) — Copyright 2026 Nelson D'Souza
(Dsouza Data Labs).
