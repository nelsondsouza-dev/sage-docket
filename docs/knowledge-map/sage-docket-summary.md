# sage-docket — End-to-End Summary

## Scope

`sage-docket` is the standalone Docket work-tracker service described by ADR-0053. It owns projects, tickets, dependencies, relations, sprints, queues, search, an append-only ticket event log, and a field-level door model for the `docket` service. It is a Rust crate (`sage_docket`) plus one binary (`docket`) that can serve HTTP, invoke operations over HTTP, or expose a stdio MCP front-end. Its only network dependency is `sage-badge` over HTTP (ADR-0054): every operation authenticates against the badge office before its payload is parsed, and a badge-stream consumer revokes claims on badge suspension, retirement, or door revocation.

This summary is derived from `Cargo.toml`, `SPEC.md`, `src/**/*.rs`, and `tests/e2e_docket.rs`. It describes the code as it exists in this repository; it does not propose behavior that is not implemented.

## Executive Summary

- **One canonical operation table, three transports.** All 34 operations are defined once in `src/ops/mod.rs::OP_SPECS`. HTTP (`POST /api/docket/v1/ops/{name}`), the CLI (`docket op <name>` and the `docket <name>` fallback), and MCP `tools/call` all reach the same `ops::dispatch` path.
- **Authentication precedes parsing.** `src/server.rs::run_op` extracts the bearer token, calls `BadgeClient::check`, and only then reads and parses the request body. A badge-office outage yields `503 badge_unavailable`, never a payload error.
- **Field-level doors, not coarse roles.** Eight rights (`read`, `file`, `describe`, `decide`, `plan`, `claim`, `review`, `administer`) gate operations. Doors may be `all`, `project`, or `channel` scoped, and `Owner`/`Chief` badges implicitly hold every right with no claim limit. A guest wall keeps `Visitor` badges out of non-guest projects.
- **A fenced ticket state machine.** Tickets move through `Backlog`, `Blocked`, `Ready`, `Claimed`, `Review`, `Done`, and `Cancelled` on 18 edges and 24 documented transitions. Claims carry an epoch, a lease deadline, and the badge-stream sequence observed at claim time. Stale epochs are rejected; a lapsed claim is taken over with `epoch + 1`.
- **Atomic dependency and sprint effects.** Accepting a review decrements every dependent in the same transaction. Promoting a Backlog ticket walks its `parent` descendants breadth-first and promotes Backlog children too. Closing a sprint clears `sprint` on every non-`done`/non-`cancelled` ticket and writes one `ticket.sprint_closed` event per cleared ticket.
- **Durability and replay.** State lives in a single SQLite database in WAL mode with `STRICT` tables. Write operations with a non-empty `command_id` store a receipt keyed by operation, actor, and payload hash; replay returns the stored response, while a reused id with a different payload is a conflict.
- **Bounded contracts.** Request bodies are capped at 1,048,576 bytes. JSON output is capped at 32,768 bytes. Pages default to 50 rows and cap at 200. Titles are at most 200 bytes; descriptions and plans at most 16,384 bytes; leases are 60,000–86,400,000 ms.
- **Verified test surface.** `CARGO_BUILD_JOBS=1 cargo test --offline -- --test-threads=1` passes 108 library unit tests and 5 end-to-end tests that drive the real `badge` binary and `spawn_server`. `cargo clippy --offline --all-targets -- -D warnings` and `cargo fmt --check` are clean.

## Repository Map

### Crate and build

| Path | Role |
| --- | --- |
| `Cargo.toml` | Crate metadata, library `sage_docket`, binary `docket`, dependencies, `unsafe_code = "forbid"`, `unwrap_used = "deny"`. |
| `Cargo.lock` | Resolved dependency graph. |
| `SPEC.md` | ADR-0053 behavior contract: shapes, state-machine edges, door catalogue, bounds. |
| `src/lib.rs` | Crate root; re-exports `DocketError`, `DocketStore`, and `types::*`. |
| `src/bin/docket.rs` | Binary entry point; maps errors to exit codes. |
| `src/cli.rs` | Clap definition and transport adapter for `serve`, `ops`, `op`, `mcp`, and external-subcommand fallback. |

### Runtime modules

| Path | Role |
| --- | --- |
| `src/types.rs` | IDs, projects, tickets, states, priorities, relations, dependencies, sprints, events, door scopes, `Caller`, validation constants and helpers. |
| `src/error.rs` | `DocketError` (`thiserror`), machine-readable `code()`, HTTP `status_code()`. |
| `src/doors.rs` | `SERVICE_NAME = "docket"`, `Right`, guest wall, right checks, review separation, assignee gate, claim limits. |
| `src/machines.rs` | Ticket state machine: `TLA_ALLOWED_EDGES`, `next_machine_state`, pure state applicators for file/promote/shelve/block/dep/claim/renew/release/submit/expire/revoke/accept/send-back/cancel. |
| `src/ops/mod.rs` | `OP_SPECS` (34 operations), `find_op`, `dispatch`, idempotency receipts, payload parsing, operation handlers, output-size enforcement. |
| `src/server.rs` | Axum router, `/health`, ops routes, event stream, bearer extraction, badge check ordering, host allowlist, security headers, error rendering, background badge-stream poller. |
| `src/badge_client.rs` | HTTP client for `POST /api/badge/v1/check` and `GET /api/badge/v1/stream`; caller/door parsing; refusal mapping; secret redaction. |
| `src/badge_stream.rs` | Badge-stream event parsing and `ConsumerFreesOnlyEarlierClaims` revocation logic. |
| `src/client.rs` | Typed HTTP client used by the CLI and MCP proxy. |
| `src/mcp.rs` | Line-delimited JSON-RPC 2.0 stdio server; tool list derived from `OP_SPECS` and live doors. |

### Storage modules

| Path | Role |
| --- | --- |
| `src/store/mod.rs` | `DocketStore` wrapper around one SQLite connection and a broadcast channel; open/in-memory, subscription, receipts, metadata. |
| `src/store/schema.rs` | `SCHEMA_SQL`: `meta`, `projects`, `sprints`, `tickets`, `deps`, `relations`, `events`, `receipts`, FTS5 table and triggers, indexes. |
| `src/store/projects.rs` | Project create/get/list/archive; metadata get/set. |
| `src/store/tickets.rs` | Ticket file/get/list/describe/plan/decide/promote/shelve/cancel, deps, relations, claim lifecycle, expiry/revocation sweeps, queue/needs/search/history/events. |
| `src/store/sprints.rs` | Sprint plan/start/close/drop/get/list and sprint-close clearing. |

### Tests

| Path | Role |
| --- | --- |
| `src/**` `#[cfg(test)]` modules | Unit coverage for types, doors, machines, ops, CLI, server, badge client, MCP, and stores. |
| `tests/e2e_docket.rs` | Five scenarios driving the real `badge` binary and a real `spawn_server`: fail-closed badge outage, field doors/project scope/`max_live`, guest wall/no self-review/dependency unblock, fencing/cascade/cycle/sprint close, and live stream revocation/sequence guard. |

## Runtime Architecture

```mermaid
%%{init: {"theme": "base", "themeVariables": {"fontFamily": "Berkeley Mono, JetBrains Mono, IBM Plex Mono, ui-monospace, Consolas, monospace", "primaryColor": "#fafaf7", "primaryTextColor": "#1a1a1a", "primaryBorderColor": "#1a1a1a", "lineColor": "#3a3a3a", "secondaryColor": "#efefe7", "tertiaryColor": "#e2e2da"}}}%%
flowchart LR
    CLI["docket CLI"] --> HTTP["axum HTTP server"]
    MCP["stdio MCP"] --> HTTP
    HTTP --> OPS["ops dispatch"]
    OPS --> DOORS["field doors + guest wall"]
    OPS --> STORE["SQLite store WAL"]
    STORE --> EVENTS["ticket events"]
    HTTP --> BADGE["BadgeClient"]
    BADGE --> OFFICE["sage-badge office"]
    POLL["badge stream poller"] --> BADGE
    POLL --> STORE
```

The HTTP server is the single writer in deployed use. The CLI and MCP front-end are HTTP clients; the library can host a store directly for embedded or test use. The optional poller runs only when a stream secret is configured.

## End-To-End Request/Workflow Flow

```mermaid
%%{init: {"theme": "base", "themeVariables": {"fontFamily": "Berkeley Mono, JetBrains Mono, IBM Plex Mono, ui-monospace, Consolas, monospace", "primaryColor": "#fafaf7", "primaryTextColor": "#1a1a1a", "primaryBorderColor": "#1a1a1a", "lineColor": "#3a3a3a", "secondaryColor": "#efefe7", "tertiaryColor": "#e2e2da"}}}%%
flowchart TB
    A["transport call"] --> B["extract bearer"]
    B --> C["badge check fail closed"]
    C --> D["parse bounded JSON"]
    D --> E["door and guest wall"]
    E --> F["transactional operation"]
    F --> G["event and receipt write"]
    G --> H["32 KiB output check"]
    H --> I["JSON response"]
```

For `claim`, the server first settles badge-stream events and advances the caller watermark on a best-effort basis. The operation still proceeds if the stream is unavailable; the recorded `badge_stream_seq` is then the latest watermark the server could observe.

## Primary Runtime Behavior

### Authentication and request ordering

1. `run_op` requires `Authorization: Bearer <secret>`; a missing or empty token returns `401 unauthorized` before body work.
2. `BadgeClient::check` posts `{ "service": "docket" }` to `{badge_url}/api/badge/v1/check` with the bearer token and optional `X-Badge-Fingerprint`. A transport failure or malformed response maps to `503 badge_unavailable`; refusals map to `401` or `403` according to the badge refusal code.
3. Only after a successful check is the body read (limit 1,048,576 bytes) and parsed. Whitespace-only bodies become `{}`.
4. `Idempotency-Key` (or a top-level `command_id` string in the payload) is selected before dispatch. The header wins over the payload.
5. Unknown operation names return `404 not_found`.
6. For `claim` only, `badge_stream::poll_once` runs before dispatch, and the store watermark is merged into `caller.current_stream_seq`. Poll failures are ignored.

`GET /api/docket/v1/ops` and `GET /health` do not authenticate. `GET /api/docket/v1/stream` authenticates, checks the unscoped `read` right, then returns events from the append-only `events` table.

### Doors and visibility

- `Caller::has_right_on` grants access when the badge kind is `Owner` or `Chief`, or a door matches the right and, for project-scoped checks, the project slug. An unscoped check treats any matching right as sufficient regardless of door scope.
- Operations mostly check the right on the ticket's project. `project-create` uses the unscoped `administer` check; stream uses the unscoped `read` check.
- `check_guest_wall` refuses `Visitor` badges on any project whose audience is not `guest`. `project-create` separately refuses a visitor creating an `in_house` project.
- `Owner` and `Chief` bypass the claim `max_live` bound. Other badges use the maximum `max_live` among matching `claim` grants for the ticket's project. The bound counts live claims held by the badge; renewing or extending an already-live own claim does not spend another slot.
- Non-owner callers cannot claim a ticket assigned to another badge. Review accept/send-back refuse the submitter unless the caller is `Owner`.

### Ticket state machine

States serialize with a `state` tag:

| State | Payload |
| --- | --- |
| `backlog` | `last_epoch` |
| `blocked` | `waiting` (>= 1), `last_epoch` |
| `ready` | `last_epoch` |
| `claimed` | `holder`, `epoch`, `until`, `badge_stream_seq` |
| `review` | `submitter`, `epoch` |
| `done` | `accepted_by` |
| `cancelled` | `by`, `reason` |

Documented transitions in `machines::TLA_ALLOWED_EDGES`:

| From | Edge | To |
| --- | --- | --- |
| none | file_backlog | backlog |
| none | file_blocked | blocked |
| none | file_ready | ready |
| backlog | promote_blocked | blocked |
| backlog | promote_ready | ready |
| backlog | cancel | cancelled |
| blocked | dep_done_more | blocked |
| blocked | dep_done_last | ready |
| blocked | shelve | backlog |
| blocked | cancel | cancelled |
| ready | claim | claimed |
| ready | block | blocked |
| ready | shelve | backlog |
| ready | cancel | cancelled |
| claimed | claim | claimed |
| claimed | renew | claimed |
| claimed | release | ready |
| claimed | submit | review |
| claimed | expire | ready |
| claimed | revoke | ready |
| claimed | cancel | cancelled |
| review | accept | done |
| review | send_back | ready |
| review | cancel | cancelled |

`done` and `cancelled` have no outgoing edges. Epochs advance when a claim is taken from `ready` or when a lapsed claim is taken over; a live own claim renewed through `claim` keeps its epoch. Release, submit, renew, and ordinary claim all require a live claim and a matching epoch when one is supplied.

### Dependencies, relations, and sprints

- Dependencies are directed `blocker -> blocked`. Adding a dependency is refused if the blocked ticket is not `backlog`, `blocked`, or `ready`, if the edge already exists, or if it would create a cycle. An open blocker moves a `ready` blocked ticket to `blocked(waiting: 1)`, increments an already `blocked` counter, and leaves `backlog` unchanged.
- Filing with `commit: false` always lands in `backlog`, even with blockers. Filing with `commit: true` lands in `blocked(waiting = open blockers)` when blockers are open, otherwise `ready`.
- Relations are `parent`, `related`, or `duplicate_of`. At most one parent is allowed per ticket (unique partial index), parent cycles are rejected, and `duplicate_of` requires both tickets in the same project.
- Accepting a review resolves every dependent in the same transaction: `waiting > 1` decrements, `waiting == 1` moves to `ready`. Cancelling a ticket is refused while any non-`done`/non-`cancelled` ticket depends on it.
- Sprints move `planned -> active -> closed`, or `planned -> dropped`. A unique partial index allows at most one active sprint per project. Dropping requires a planned sprint with no referencing tickets. Closing clears `sprint` on all non-`done`/non-`cancelled` tickets in the sprint and emits `ticket.sprint_closed` for each.

### Badge-stream revocation

`badge_stream::process_stream_event` handles three event kinds:

- `badge.suspended` and `badge.retired` attempt to revoke all claims held by the event badge.
- `door.revoked` does so only when the payload names `service == "docket"` and either omits `right` or names `right == "claim"`.
- Any other kind advances the stored watermark but revokes nothing.

Revocation applies only when `event.seq > claim.badge_stream_seq` (`machines::apply_revoke`). This implements Finding #6, `ConsumerFreesOnlyEarlierClaims`: an event at or before the sequence recorded at claim time never frees that claim. The poller stores the maximum observed sequence in `meta["badge_stream_seq"]`.

### Idempotency receipts

For write operations (every operation whose right is not `read`) with a non-empty command id:

- The request hash is `"{op_name}:{badge}:{payload_json}"`.
- An existing receipt with the same hash returns the stored JSON without re-executing.
- An existing receipt with a different hash returns `409 conflict` (`command_id reused with different payload`).
- A new receipt is stored in `receipts` after successful execution, before the output-size check.

Read operations ignore command ids.

### Events and search

Every ticket mutation that goes through the store appends an `events` row with an autoincrement `seq`, ticket id, timestamp, actor, kind, and JSON payload. Observed kinds include `ticket.filed`, `ticket.described`, `ticket.planned`, `ticket.decided`, `ticket.promoted`, `ticket.shelved`, `ticket.cancelled`, `ticket.dep_added`, `ticket.dep_resolved`, `ticket.claimed`, `ticket.renewed`, `ticket.released`, `ticket.submitted`, `ticket.status`, `ticket.build_linked`, `ticket.accepted`, `ticket.sent_back`, `ticket.claim_expired`, `ticket.claim_revoked`, and `ticket.sprint_closed`.

Ticket text is mirrored into an FTS5 virtual table by insert/delete/update triggers. `search` sanitizes whitespace-separated tokens to alphanumeric/underscore/hyphen words, quotes each token, and joins them with `AND`. A query with no usable token returns an empty list.

## Contracts And Interfaces

### HTTP

| Method and path | Authentication | Behavior |
| --- | --- | --- |
| `GET /health` | none | `{"ok":true,"service":"docket"}` |
| `GET /api/docket/v1/ops` | none | `{"ops":[{"name","right","summary"}]}` for all 34 operations |
| `POST /api/docket/v1/ops/{name}` | bearer + badge check | Dispatch one operation; JSON body; optional `Idempotency-Key` |
| `GET /api/docket/v1/stream?after=<seq>&limit=<n>` | bearer + badge check + unscoped `read` | JSON `{"events":[...],"next_seq":<n>}` or SSE when `Accept: text/event-stream`; default limit 50, max 200 |

Errors use `{ "code": ..., "message": ... }` and add `door`/`detail`, `audience`/`badge`, or `limit`/`actual` for door, guest-wall, and size errors. Status mapping: `400` for `bad_request`, `validation_error`, `serialization_error`; `401` for `unauthorized`; `403` for `forbidden`, `door_closed`, `guest_wall`; `404` for `not_found`; `409` for `conflict`; `413` for `payload_too_large`; `503` for `badge_unavailable`; `500` for `storage_error` and `io_error`.

Middleware adds `x-content-type-options: nosniff`, `x-frame-options: DENY`, `referrer-policy: no-referrer`, and `content-security-policy: default-src 'self'; script-src 'none'`. Requests that present a host outside loopback, `*.ts.net`, or `100.x.y.z` are refused with `403`.

### CLI

| Command | Meaning |
| --- | --- |
| `docket serve` | Run the HTTP server until Ctrl-C. Flags: `--bind`, `--db`, `--stream-session-file`, `--stream-secret`. |
| `docket ops` | Print the canonical 34-row operation table. |
| `docket op <name>` | POST one operation over HTTP. Flags: `--json` (default `{}`), `--command-id`, `--session-file`. |
| `docket mcp` | Run the stdio MCP server; requires a session file. |
| `docket <name> ...` | External-subcommand fallback equivalent to `docket op <name> ...`. |

Global flags: `--url` (`SAGE_DOCKET_URL`, default `http://127.0.0.1:4296`) and `--badge-url` (`SAGE_BADGE_URL`, default `http://127.0.0.1:4295`). `serve --db` reads `SAGE_DOCKET_DB`; the default database is `~/.sage/docket/docket.db` (or `.sage/docket/docket.db` when no home directory is available). Session lookup uses the explicit flag, then `SAGE_DOCKET_SESSION_FILE` for `op`/`mcp`, then `SAGE_BADGE_SESSION_FILE` as a fallback.

Exit codes: `0` success; `1` actionable domain, door, or validation error; `2` CLI/transport error, including `badge_unavailable` and `io_error`.

### MCP

Line-delimited JSON-RPC 2.0 over stdio. Methods: `initialize`, `ping`, `tools/list`, `tools/call`; `notifications/*` receive no response. Default protocol version is `2024-11-05`; `serverInfo` is `sage-docket` at the crate version. Tools are `OP_SPECS` filtered by `caller.has_right(spec.right)`. The stdio proxy re-checks the badge office for `tools/list` and before each `tools/call`, then forwards the call through `DocketClient`.

### sage-badge contract

- `POST {badge_url}/api/badge/v1/check` with bearer auth and body `{"service":"docket"}`. The response supplies the badge id, kind, handle, session, and docket doors. Only doors whose service is `docket` are retained; scope may be a string (`all`, `project`, `channel`) or an object with `kind`/`type`.
- `GET {badge_url}/api/badge/v1/stream?after=<seq>&limit=<n>` with bearer auth. The client accepts a bare array, an `{events,next_seq}` envelope, or a `result` envelope, and parses `badge.suspended`, `badge.retired`, and `door.revoked` events.

The docket server forwards only the bearer token and optional fingerprint. It does not forward arbitrary caller headers.

## Deployment / Operations / Observability

- **Process shape.** One `docket serve` process owns one SQLite database. `--bind` controls the listener. `serve` creates the database parent directory, opens the store, prints `docket server listening on http://<addr>`, and waits for Ctrl-C before graceful shutdown.
- **Database.** WAL journal mode, `synchronous=NORMAL`, `busy_timeout=5000`, `foreign_keys=ON`, `STRICT` tables, `IF NOT EXISTS` schema. The database contains `meta`, `projects`, `sprints`, `tickets`, `deps`, `relations`, `events`, and `receipts`, plus `tickets_fts` and its triggers.
- **Badge-stream poller.** Enabled only when `--stream-secret` or `--stream-session-file` (or `SAGE_DOCKET_STREAM_SECRET`) resolves a secret. It polls every 250 ms as the synthetic badge id `system`; failures are logged at `debug` and do not stop the server.
- **Health and capability discovery.** `/health` is unauthenticated. `GET /api/docket/v1/ops` and `docket ops` expose the operation names, rights, and summaries without a badge check.
- **Observability surface.** The only explicit logging call in the runtime is `tracing::debug!` in the poller. There is no metrics endpoint, trace layer, or structured audit endpoint in `src/`. Operational state is observable through `/health`, the append-only `events` table, ticket history, and process logs.
- **Security posture.** Authentication fails closed on badge-office unavailability. Error rendering redacts the bearer token from messages. Host checking and security headers are applied to every route, including refusal responses. The server itself speaks plain HTTP; binding and network placement are deployment responsibilities.
- **Test operation.** `CARGO_BUILD_JOBS=1 cargo test --offline -- --test-threads=1` runs 108 library tests and 5 end-to-end tests. The end-to-end suite starts a real `badge` binary from `SAGE_BADGE_BIN` (default `badge` on `PATH`) and a real docket server on loopback ports.

## Audit Findings

| # | Finding | Evidence | Impact |
| --- | --- | --- | --- |
| 1 | The event stream uses an unscoped `read` check and does not apply the guest wall or project scope to event payloads. | `src/server.rs::read_stream` calls `doors::require_right(&caller, Right::Read)`; `door scope` matching in `src/doors.rs` treats any matching right as sufficient for unscoped checks; `store.events_after` selects all events. | A badge with `read` on one project can receive event payloads, including full ticket objects, from every project. |
| 2 | Expired claims are not swept by a background loop. | `sweep_expired_claims` exists and is unit-tested, but the server only calls `badge_stream::poll_once`; no production caller of the sweep was found. | A lapsed claim remains `claimed` in storage until a later `claim` takes it over (`epoch + 1`) or an operator invokes the store. Queue views do not show it as `ready` in the meantime. |
| 3 | The in-process broadcast channel is not wired to the HTTP stream. | `DocketStore::subscribe` and `emit_event` exist; `read_stream` reads the `events` table via `events_after`. | SSE responses are finite snapshots, not long-lived pushes. Clients must poll with `after`. The broadcast channel has no consumer in the repository. |
| 4 | Review-separation and assignee-gate helpers are duplicated by inline store checks. | `doors::check_review_separation` and `doors::check_assignee_gate` are exercised in unit tests only; `tickets.rs::accept_ticket`, `send_back_ticket`, and `claim_ticket` implement equivalent checks. | Two sources of truth can drift if one path changes. |
| 5 | Relation mutations do not append ticket events. | `add_relation` and `remove_relation` write `relations` rows but do not call `insert_event`; other ticket mutations do. | Parent/related/duplicate changes are absent from `ticket-history` and the event stream. |
| 6 | The read stream and operation catalogue are broadly discoverable. | `GET /api/docket/v1/ops` and `docket ops` require no badge; stream only requires unscoped `read`. | Capability and event metadata exposure is wider than per-project authorization. |
| 7 | Visibility filtering happens after SQL `LIMIT`. | `ops::ticket_list` and `ops::search` call the store with the requested limit, then filter by guest wall and project rights via `visible_tickets`. | A caller can receive fewer rows than requested even when more visible matches exist; paging can skip visible tickets. |
| 8 | The 32 KiB output cap can turn a legitimate large read into an error. | `ops::dispatch` checks `MAX_JSON_OUTPUT_BYTES` after serializing; `ticket-list` with a large `limit` is unit-tested to return `TooLarge`. | Callers must page with smaller limits; the cap is not a truncation mechanism. |
| 9 | Claim watermark freshness is best-effort. | `run_op` ignores errors from `poll_once` before `claim`; the claim still proceeds with the last stored watermark. | A badge-office stream outage can delay revocation visibility for newly recorded claims. |
| 10 | Project and sprint lifecycle changes have little event coverage. | Project create/archive and sprint plan/start/drop write no ticket events; only sprint close emits `ticket.sprint_closed`. | Administrative history is not reconstructable from the ticket event log. |
| 11 | `project-archive` is idempotent for already archived projects. | `archive_project` updates `life = 'archived'` and `updated_at` regardless of current life; only claimed/review tickets block it. | Repeated archive calls succeed and move `updated_at`; absence of an error may surprise callers expecting a one-shot transition. |
| 12 | The end-to-end tests depend on an external badge binary path. | `tests/e2e_docket.rs::badge_bin` reads `SAGE_BADGE_BIN` with a machine-specific default. | The suite is repeatable on this host but not self-contained from a clean checkout without that binary. |

## Open Questions

1. Should `GET /api/docket/v1/stream` enforce project-scoped `read` and the guest wall per event, rather than one unscoped check?
2. Should expired claims be swept by a scheduled server task so `ready` queues reflect lapsed leases without a new claim attempt?
3. Should the broadcast channel feed a long-lived SSE connection instead of the current finite read from `events`?
4. Should `ticket-link` and `ticket-unlink` emit audit events, and should relation changes appear in `ticket-history`?
5. Should project and sprint lifecycle transitions be recorded in the event log for operational reconstruction?
6. Should the operation catalogue be authenticated, or is unauthenticated discovery intentional?
7. Is the 32 KiB cap intended to reject large reads, or should list operations truncate and expose a continuation cursor?
8. Is the bare-string badge response (treated as a `visitor`) a supported badge-office shape or a compatibility fallback?
9. Should cancelling a `claimed` ticket require the claim holder or an explicit owner override, in addition to the `decide` right?
10. Should the idempotency receipt be written only after the output-size check, so a `payload_too_large` response is not replayed?
