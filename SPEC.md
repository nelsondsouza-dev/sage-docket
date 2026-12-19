# sage-docket Specification (ADR-0053 Complete Standalone)

The work tracker (**Docket**): tickets, projects, queues, sprints, and field-level doors, verified against `sage-badge` (ADR-0054).

## Core Architecture & Boundaries
- Binary: `docket` (`docket serve`, `docket <op>`, `docket mcp`).
- HTTP API: `/api/docket/v1` (`POST /api/docket/v1/ops/{name}`, `GET /api/docket/v1/ops`, `GET /api/docket/v1/stream?after=<seq>`, `GET /health`).
- Depends ONLY on `sage-badge` over HTTP:
  1. `POST {badge_url}/api/badge/v1/check` before parsing operation payloads (fail closed if badge office unreachable).
  2. `GET {badge_url}/api/badge/v1/stream?after=<seq>` consumer implementing **Finding #6 (`ConsumerFreesOnlyEarlierClaims`)**: revokes a `Claimed` ticket back to `Ready` ONLY when the badge event (`badge.suspended`, `badge.retired`, `door.revoked`) has `seq > claim.badge_stream_seq` (and for `door.revoked`, matches `service == "docket"` and `right == "claim"`).

## Data Shapes
- `ProjectKey`: `^[A-Z][A-Z0-9]{1,9}$`, immutable at `project-create`.
- `Project`: `{ key, slug, title, audience (InHouse | Guest, immutable), life (Active | Archived) }`. Archive refused while any ticket in it is `Claimed` or `Review`.
- `TicketId`: `<KEY>-<n>`, monotonic `n` per project.
- `TicketState`:
  - `Backlog { last_epoch: u64 }`
  - `Blocked { waiting: u32, last_epoch: u64 }` (`waiting >= 1`; `last_epoch` preserved across post-filing `block`)
  - `Ready { last_epoch: u64 }`
  - `Claimed(Claim)` where `Claim { holder: BadgeId, epoch: u64, until: i64, badge_stream_seq: i64 }`
  - `Review { submitter: BadgeId, epoch: u64 }`
  - `Done { accepted_by: BadgeId }`
  - `Cancelled { by: BadgeId, reason: String }`
- `Priority`: `0` (None), `1` (Urgent), `2` (High), `3` (Medium), `4` (Low).
- `RelationKind`: `Parent` (at most one parent per ticket), `Related`, `DuplicateOf` (same project only!).
- `SprintLife`: `Planned` -> `Active` (at most one `Active` sprint per project via unique partial index) -> `Closed` (clears `sprint` on all non-Done/non-Cancelled tickets in same tx with one event each); `Planned` -> `Dropped` (only if no ticket names it).

## Ticket State Machine Edges (`Docket.tla` Bidirectional Conformance)
- `(none, file_backlog) -> backlog`
- `(none, file_blocked) -> blocked` (requires `decide` door, `n > 0` open deps)
- `(none, file_ready) -> ready` (requires `decide` door, `0` open deps)
- `(backlog, promote_blocked) -> blocked`
- `(backlog, promote_ready) -> ready`
- `(ready, shelve) -> backlog`
- `(blocked, shelve) -> backlog`
- `(ready, block) -> blocked` (Inc 4 post-filing dep; cycle check enforced!)
- `(blocked, dep_done_more) -> blocked` (`waiting > 1` -> `waiting - 1`)
- `(blocked, dep_done_last) -> ready` (`waiting == 1` -> `Ready`)
- `(ready, claim) -> claimed` (increments `epoch`, enforces `max_live` from `docket:claim` door, enforces `assignee` gate unless owner, lease `[60_000, 86_400_000]` ms)
- `(claimed, claim) -> claimed` (renews own live claim OR claims lapsed claim with `epoch + 1`)
- `(claimed, renew) -> claimed` (holder + matching epoch + live)
- `(claimed, release) -> ready` (holder + matching epoch + live)
- `(claimed, submit) -> review` (holder + matching epoch + live)
- `(claimed, expire) -> ready` (`until <= now`)
- `(claimed, revoke) -> ready` (badge stream consumer or door revocation)
- `(review, accept) -> done` (`reviewer != submitter` unless `Owner`; decrements dependents in same tx!)
- `(review, send_back) -> ready` (`reviewer != submitter` unless `Owner`)
- `(backlog | blocked | ready | claimed | review, cancel) -> cancelled` (refused if any non-Done/non-Cancelled ticket depends on it)

## Field-Level Doors (`docket` service)
- `read`: all read ops (`project-list`, `project-show`, `ticket-show`, `ticket-list`, `ticket-history`, `sprint-list`, `sprint-show`, `queue`, `needs`, `search`)
- `file`: `ticket-file` (lands in `Backlog` unless caller also holds `decide` and passes `commit: true`)
- `describe`: `ticket-describe`, `ticket-link`, `ticket-unlink`
- `decide`: `ticket-decide`, `promote` (commits parent + Backlog children cascade!), `shelve`, `cancel`
- `plan`: `ticket-plan`, `dep-add` (cycle-checked, `Ready` -> `Blocked` preserving `last_epoch`)
- `claim` (`max_live`): `claim`, `renew`, `release`, `submit`, `ticket-status`, `build-link`
- `review`: `accept`, `send-back`
- `administer`: `project-create`, `project-archive`, `sprint-plan`, `sprint-start`, `sprint-close`, `sprint-drop`

## Bounds & Constraints
- Title: 1..=200 bytes; Description & Plan: <= 16_384 bytes; Lease: `60_000..=86_400_000` ms; Page size: default 50, max 200; JSON output <= 32 KiB.
- `#![forbid(unsafe_code)]`, `#![deny(clippy::unwrap_used)]`, `thiserror` in lib, `anyhow` in CLI, `CARGO_BUILD_JOBS=1 cargo test -- --test-threads=1`.
