# sage-docket — Knowledge Map

This knowledge map summarizes what `sage-docket` is, how it is invoked and operated, and the concepts that explain its behavior. It is scoped to the implementation in this repository (`Cargo.toml`, `SPEC.md`, `src/**/*.rs`, `tests/e2e_docket.rs`).

## Contents

- [View 1 — Factual](#view-1--factual)
- [View 2 — Procedural](#view-2--procedural)
- [View 3 — Conceptual](#view-3--conceptual)
- [View 4 — Questions](#view-4--questions)

## View 1 — Factual

### Identity and entry points

| Fact | Value | Source |
| --- | --- | --- |
| Crate | `sage-docket`, library `sage_docket`, edition 2021, version 0.1.0 | `Cargo.toml` |
| Binary | `docket`, entry `src/bin/docket.rs` | `Cargo.toml` |
| Architecture record | ADR-0053, verified against `sage-badge` (ADR-0054) | `Cargo.toml`, `SPEC.md` |
| Rust policy | `#![forbid(unsafe_code)]`, `#![deny(clippy::unwrap_used)]` | `src/lib.rs`, `src/bin/docket.rs` |
| Error policy | `thiserror` in library, `anyhow` in CLI/MCP | `Cargo.toml`, `src/error.rs`, `src/cli.rs` |

### Durable entities

| Entity | Key fields | Identity and notes |
| --- | --- | --- |
| `Project` | `key`, `slug`, `title`, `audience`, `life`, `created_at`, `updated_at` | `key` matches `^[A-Z][A-Z0-9]{1,9}$` and is immutable at create; `audience` is `in_house` or `guest` and immutable at create; `life` is `active` or `archived`. |
| `Ticket` | `id`, `project`, `seq`, `title`, `description`, `plan`, `priority`, `labels`, `state`, `assignee`, `sprint`, `build_id`, `created_by`, times | `id` is `<KEY>-<n>`; `n` is monotonic per project; `state` is a tagged enum. |
| `Dependency` | `blocker`, `blocked`, `created_by`, `created_at` | Directed blocker-to-blocked edge; self-edges and cycles are refused. |
| `Relation` | `from`, `kind`, `to`, `created_by`, `created_at` | `parent`, `related`, `duplicate_of`; one parent per ticket; `duplicate_of` must stay in one project. |
| `Sprint` | `id`, `project`, `name`, `goal`, `life`, `started_at`, `closed_at`, `created_at` | One active sprint per project; drop only when unreferenced. |
| `TicketEvent` | `seq`, `ticket`, `at`, `actor`, `kind`, `payload` | Append-only; `seq` is SQLite autoincrement. |
| Receipt | `command_id`, `op`, `actor`, `request_hash`, `response_json`, `created_at` | Idempotency record for write operations. |

### Operations and rights

`src/ops/mod.rs::OP_SPECS` is the single operation table. There are 34 entries:

| Right | Operations |
| --- | --- |
| `administer` | `project-create`, `project-archive`, `sprint-plan`, `sprint-start`, `sprint-close`, `sprint-drop` |
| `read` | `project-list`, `project-show`, `ticket-show`, `ticket-list`, `ticket-history`, `sprint-list`, `sprint-show`, `queue`, `needs`, `search` |
| `file` | `ticket-file` |
| `describe` | `ticket-describe`, `ticket-link`, `ticket-unlink` |
| `plan` | `ticket-plan`, `dep-add` |
| `decide` | `ticket-decide`, `promote`, `shelve`, `cancel` |
| `claim` | `claim`, `renew`, `release`, `submit`, `ticket-status`, `build-link` |
| `review` | `accept`, `send-back` |

### Interfaces

| Interface | Surface | Details |
| --- | --- | --- |
| HTTP | `GET /health`, `GET /api/docket/v1/ops`, `POST /api/docket/v1/ops/{name}`, `GET /api/docket/v1/stream` | Bearer auth for ops and stream; badge check before body parse on ops. |
| CLI | `docket serve`, `docket ops`, `docket op <name>`, `docket mcp`, `docket <name>` fallback | Defaults: docket `http://127.0.0.1:4296`, badge `http://127.0.0.1:4295`. |
| MCP | JSON-RPC 2.0 over stdio | `initialize`, `ping`, `tools/list`, `tools/call`; default protocol `2024-11-05`. |
| Badge dependency | `POST /api/badge/v1/check`, `GET /api/badge/v1/stream` | The only external network dependency. |

### Numeric bounds

| Bound | Value | Source |
| --- | --- | --- |
| Project key length | 2..=10 bytes; first `A-Z`, rest `A-Z0-9` | `types::ProjectKey::parse` |
| Ticket id | `<KEY>-<positive integer without leading zero>` | `types::TicketId::parse` |
| Title | 1..=200 bytes, trimmed non-empty | `types::MAX_TITLE_BYTES`, `validate_title` |
| Description and plan | <= 16,384 bytes | `types::MAX_TEXT_BYTES`, `validate_text` |
| Labels | <= 32; each trimmed lowercase 1..=40 bytes; de-duplicated and sorted | `types::MAX_LABELS`, `normalize_labels` |
| Slug | 1..=64 bytes of `a-z`, `0-9`, `-`, `_` | `types::validate_slug` |
| Lease | 60,000..=86,400,000 ms; claim default 600,000 ms | `types::MIN_LEASE_MS`, `MAX_LEASE_MS`, `ops::ticket_flow_op` |
| Page | default 50, max 200 | `types::DEFAULT_PAGE_LIMIT`, `MAX_PAGE_LIMIT` |
| JSON output | <= 32,768 bytes | `types::MAX_JSON_OUTPUT_BYTES`, `ops::dispatch` |
| Request body | <= 1,048,576 bytes | `server::MAX_REQUEST_BODY_BYTES` |
| Stream limit | default 50, cap 200 | `server::DEFAULT_STREAM_LIMIT` |

### Exit and error codes

| Layer | Values |
| --- | --- |
| CLI exit | `0` success; `1` domain/door/validation; `2` CLI/transport, `badge_unavailable`, `io_error` |
| Error codes | `bad_request`, `unauthorized`, `forbidden`, `door_closed`, `guest_wall`, `not_found`, `conflict`, `validation_error`, `payload_too_large`, `badge_unavailable`, `storage_error`, `serialization_error`, `io_error` |
| HTTP status | `400`, `401`, `403`, `404`, `409`, `413`, `500`, `503` as mapped in `DocketError::status_code` |

## View 2 — Procedural

### Start a server

1. Resolve the database: `--db`, else `SAGE_DOCKET_DB`, else `~/.sage/docket/docket.db`.
2. Create the parent directory if needed.
3. Open `DocketStore` (WAL, `STRICT` schema, FTS triggers).
4. Resolve an optional stream secret from `--stream-secret` or `--stream-session-file`.
5. Construct `ServerConfig` with bind address, `BadgeClient`, secret, and clock.
6. `spawn_server` binds the listener, starts axum, and optionally starts the 250 ms badge-stream poller.
7. Print the listening URL; wait for Ctrl-C; shut down axum and the poller.

### Execute an HTTP operation

1. `POST /api/docket/v1/ops/{name}` with `Authorization: Bearer <secret>`.
2. Extract the bearer token; if absent, return `401`.
3. Read `X-Badge-Fingerprint` if present and clone the badge client with it.
4. Call `BadgeClient::check`; on failure return `badge_unavailable`, `unauthorized`, or `forbidden`.
5. Read at most 1,048,576 body bytes; parse JSON (whitespace-only becomes `{}`).
6. Choose the command id from `Idempotency-Key`, else the payload's `command_id`.
7. Reject unknown operation names with `404`.
8. For `claim`, poll the badge stream once (best effort) and merge the watermark.
9. Call `ops::dispatch`:
   1. Find the spec; decide whether the operation is a write (right is not `read`).
   2. For writes with a command id, compute the request hash and check `receipts`; an identical replay returns the stored response, and a different payload is a conflict.
   3. Execute the operation handler, which performs guest-wall, door, and store checks.
   4. Serialize the result.
   5. For writes with a command id, save the receipt.
   6. Enforce the 32 KiB output cap.
10. Return `200` JSON, or the mapped error response.

### File and commit a ticket

1. `ticket-file` requires `file` on the project; `commit: true` additionally requires `decide`.
2. Validate title, description, plan, labels, and slug/project existence.
3. Refuse an archived project.
4. Resolve an open sprint by id or name (`planned` or `active` only).
5. Deduplicate blockers, count those whose state is not `done`/`cancelled`.
6. Allocate `next_seq` inside the transaction.
7. Choose state: `commit: false -> backlog`; `commit: true` and open deps `> 0 -> blocked(waiting=n)`; otherwise `ready`.
8. Insert the ticket, blocker rows, and a `ticket.filed` event in one transaction.

### Claim, work, submit, review

1. `claim` requires `claim` on the project, an active project, and an assignee match unless `Owner`.
2. Non-owner/chief callers check `max_live` against live claims, unless this is their own live claim.
3. `apply_claim`:
   - from `ready`: `epoch = last_epoch + 1`, `until = now + lease_ms`, record `badge_stream_seq`.
   - from a live own `claimed`: keep epoch, extend `until`, keep the maximum stream sequence.
   - from a lapsed `claimed`: `epoch + 1`, replace the holder and sequence.
   - otherwise: conflict.
4. `renew` requires holder, optional matching epoch, and a live lease; it extends the deadline and keeps the epoch/sequence.
5. `release` returns `ready` with `last_epoch = claim.epoch`.
6. `submit` returns `review { submitter, epoch }`; an optional `build_id` (or `build`) is stored.
7. `ticket-status` and `build-link` require the caller's live claim.
8. `accept` requires `review`; the submitter cannot accept unless `Owner`; the result is `done` and every dependent is resolved in the same transaction.
9. `send-back` requires `review`; the submitter cannot send back unless `Owner`; the result is `ready { last_epoch = review.epoch }`.

### Promote a backlog tree

1. `promote` requires `decide`.
2. Promote the target via `apply_promote` (open deps -> `blocked`, else `ready`).
3. Breadth-first traverse `relations` rows where `kind = 'parent'` and `to_id` is the current ticket; those rows name children.
4. Promote each child that is in `backlog`; skip non-backlog children but continue traversing.
5. Emit one `ticket.promoted` event per promoted ticket in the same transaction.
6. Return the primary ticket's fields plus a `tickets` array.

### Revoke a claim from the badge stream

1. Poll `GET /api/badge/v1/stream?after=<stored seq>&limit=200`.
2. For each event:
   - `badge.suspended`/`badge.retired`: select tickets whose `claim_holder` equals the event badge.
   - `door.revoked`: only if payload `service == "docket"` and `right` is absent or `claim`.
3. For each candidate, apply `apply_revoke`: free to `ready` only if `event.seq > claim.badge_stream_seq`.
4. Write `ticket.claim_revoked` per freed ticket.
5. Store `max(previous watermark, event.seq)` in `meta["badge_stream_seq"]`.

### Close a sprint

1. `sprint-close` requires `administer` on the project.
2. Load the sprint; require `life = active`.
3. Select tickets in the sprint whose state is not `done` or `cancelled`.
4. Set their `sprint = NULL` and `updated_at = now`.
5. Set the sprint to `closed` with `closed_at = now`.
6. Insert `ticket.sprint_closed` for each cleared ticket.
7. Commit; broadcast events.

## View 3 — Conceptual

### Concept diagram

```mermaid
%%{init: {"theme": "base", "themeVariables": {"fontFamily": "Berkeley Mono, JetBrains Mono, IBM Plex Mono, ui-monospace, Consolas, monospace", "primaryColor": "#fafaf7", "primaryTextColor": "#1a1a1a", "primaryBorderColor": "#1a1a1a", "lineColor": "#3a3a3a", "secondaryColor": "#efefe7", "tertiaryColor": "#e2e2da"}}}%%
flowchart LR
    DOORS["field-level doors"] --> MACHINE["ticket state machine"]
    MACHINE --> EPOCH["claim epochs and leases"]
    EPOCH --> WATERMARK["revocation watermark"]
    WATERMARK --> STREAM["badge stream consumer"]
    MACHINE --> SCHEMA["SQLite schema"]
    SCHEMA --> EVENTS["append-only events"]
    EVENTS --> FTS["FTS5 search"]
    SCHEMA --> PLANNING["projects and sprints"]
```

### Core concepts

**Single operation table.** The operation name, required right, payload parser, handler, MCP tool, and CLI name are keyed to the same names in `OP_SPECS`. This is the main anti-drift device: the HTTP/CLI/MCP surfaces cannot advertise an operation that the dispatcher does not know, and MCP tool visibility is filtered by the caller's live rights.

**Field-level doors.** Authorization is expressed as rights granted by the badge office, optionally scoped to a project. `Owner` and `Chief` are implicit superusers. A `Visitor` is additionally constrained by the guest wall. Doors are checked on the ticket's project in almost every operation, so a project-scoped grant does not authorize a different project. The stream endpoint is the observed exception: it uses an unscoped check.

**Fenced claims.** A claim is a lease with an epoch. The epoch is a fencing token: a caller that observed an older epoch cannot renew, release, or submit after a takeover. `last_epoch` survives transitions back to `ready`/`backlog`, so the next claimant receives a higher epoch. This makes stale clients fail with `conflict` instead of mutating a new holder's work.

**Revocation ordering.** Each claim records the badge-stream sequence visible at claim time. A revocation event only frees claims recorded before that event. This prevents a late-arriving suspension notice from a previous era from freeing a claim taken after the suspension was resolved.

**Append-only events.** Ticket mutations write an event row in the same transaction. The event log powers `ticket-history` and the HTTP stream, and it is the closest thing to an audit trail. Reads do not write events. Relation changes and most project/sprint lifecycle changes do not write events, so the log is not a complete administrative history.

**Durable JSON state.** Ticket state is a tagged JSON blob in `state_json`; generated columns expose `state_kind`, `claim_holder`, and `claim_until` for indexed queries. The tradeoff is schema flexibility for state variants against typed columns for every state field. FTS5 mirrors title, description, plan, and labels through triggers, so search stays synchronized within the same transaction.

**Bounded surfaces.** Input bounds and the output cap keep one operation from monopolizing a connection or producing oversized MCP/HTTP payloads. Pagination is explicit (`limit`, `offset`; `after` for the event stream). The cap applies after serialization, so a large list is an error rather than a truncated page.

### Invariants

1. A project key and slug are unique; both checks happen before insert, and constraint violations map to `conflict`.
2. A project cannot be archived while a ticket in it is `claimed` or `review`.
3. A ticket id's sequence increases monotonically per project.
4. `blocked.waiting >= 1`; resolving the last blocker moves the ticket to `ready`.
5. A claim has one holder; epochs never decrease; a live foreign claim cannot be overwritten.
6. `review.epoch` equals the submitter's claim epoch; acceptance/send-back preserve the epoch in the resulting state.
7. At most one `parent` relation per `from_id`; parent and dependency graphs are acyclic.
8. At most one `active` sprint per project; `closed` and `dropped` sprints never return to an earlier life.
9. A command id maps to one request hash; a different payload under the same id is a conflict.
10. A revocation event frees a claim only when its sequence is strictly greater than the claim's recorded sequence.

## View 4 — Questions

### Answered by the code

| Question | Answer | Evidence |
| --- | --- | --- |
| What is the canonical operation list? | 34 `OP_SPECS` entries spanning projects, tickets, flow, sprints, and queries. | `src/ops/mod.rs` |
| Does the badge check happen before or after payload parsing? | Before. Invalid bodies still return badge/transport errors when the badge office is unreachable. | `src/server.rs::run_op`; `tests/e2e_docket.rs::fail_closed_when_badge_unreachable` |
| How is a lapsed claim reclaimed? | A new `claim` sees `until <= now` and takes over with `epoch + 1`; `sweep_expired_claims` also exists but is not scheduled by the server. | `machines::apply_claim`, `store::tickets::claim_ticket`, `sweep_expired_claims` |
| Does accepting a ticket unblock dependents? | Yes, in the same transaction; `waiting > 1` decrements, `waiting == 1` moves to `ready`. | `store::tickets::accept_ticket` |
| Does promoting a parent promote children? | Yes, Backlog descendants connected by `parent` relations are promoted breadth-first. | `store::tickets::promote_ticket` |
| What happens to sprint tickets on close? | Non-`done`/non-`cancelled` tickets lose `sprint`; each cleared ticket gets a `ticket.sprint_closed` event. `done`/`cancelled` retain it. | `store::sprints::close_sprint`; e2e scenario 4 |
| Can a submitter approve their own work? | Not unless the caller is `Owner`. | `store::tickets::accept_ticket`, `send_back_ticket` |
| Can a `Visitor` read an in-house project? | No; the guest wall is checked before the door. | `doors::check_guest_wall`; e2e scenario 3 |
| Is a command id replay safe? | Yes for identical operation/actor/payload; a different payload under the same id is `conflict`. | `ops::dispatch`; `store::DocketStore::get_receipt/save_receipt` |
| How does search handle punctuation? | Tokens are reduced to alphanumeric/underscore/hyphen words, quoted, and joined with `AND`; no usable token yields no results. | `store::tickets::sanitize_fts`, `search_tickets` |
| What is the MCP default protocol? | `2024-11-05`, with server name `sage-docket`. | `src/mcp.rs::DEFAULT_PROTOCOL_VERSION`, `initialize_result` |
| Where does the default database live? | `~/.sage/docket/docket.db`, or `.sage/docket/docket.db` without a home directory; `SAGE_DOCKET_DB` overrides. | `src/cli.rs::default_db_path` |

### Open questions

| Question | Why it matters | Current state |
| --- | --- | --- |
| Should event streaming be project-scoped and guest-walled? | The stream currently uses one unscoped `read` check and returns all events. | Open; documented in the summary audit findings. |
| Should a background task expire leases? | Without it, lapsed claims stay `claimed` until a takeover or manual sweep, so queues and metrics can lag reality. | No production caller of `sweep_expired_claims`. |
| Should relation changes be audited? | Parent/related/duplicate changes are absent from ticket history. | No event rows for `add_relation`/`remove_relation`. |
| Should the broadcast channel back a long-lived SSE endpoint? | The current SSE response is a finite snapshot; clients must poll. | `subscribe` has no consumer in the repo. |
| Should project/sprint lifecycle changes be evented? | Administrative history cannot be reconstructed from ticket events. | Only sprint close emits events. |
| Is unauthenticated `GET /ops` intentional? | It exposes the full capability catalogue to any caller. | Yes today; no badge check on the route. |
| Should large lists fail or paginate? | The 32 KiB cap returns `payload_too_large` instead of truncating. | Enforced after serialization. |
| Should cancelling a claimed ticket require the holder? | Any caller with `decide` and no active dependents can cancel a claimed ticket today. | No holder check in `cancel_ticket`; the state machine permits `claimed -> cancelled`. |
| Should receipts be written after the size check? | A too-large response currently leaves a receipt that replays the same error. | Receipt save precedes the cap check. |
| Is the bare-string badge fallback intended? | `parse_caller` treats a string badge as a `visitor`, which interacts with the guest wall. | Compatibility fallback; no explicit contract in `SPEC.md`. |
