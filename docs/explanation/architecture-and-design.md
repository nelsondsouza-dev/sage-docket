# Architecture and design

`sage-docket` records projects, items, queues, sprints, and event history while leaving credential authority to an external service. Separating workflow records from credential state shapes the request flow, permission rules, watermarks, and mutex-protected database layout.

## Identity boundary and fail-closed verification

`sage-badge` owns registration, sessions, device binding, audience classification, and door grants. Docket never stores passwords or issues credentials. Instead, every operation calls `POST /api/badge/v1/check` before parsing the JSON request body. If the badge office is unreachable or times out, docket returns `503 badge_unavailable` immediately. Parsing the body only after authentication prevents an unauthenticated caller from probing payload validation during an outage.

The benefit is central revocation: suspending a badge or revoking a door takes effect on the next operation check, and a background stream poller revokes active claims held by that badge. The cost is availability coupling. Authenticated endpoints depend on badge-office uptime, leaving only `/health` and `/api/docket/v1/ops` reachable during an office outage.

Docket's badge response parser accepts both object and string badge representations plus multiple scope spellings. Keeping the parser tolerant avoids tight coupling to minor badge-office format changes without duplicating schemas across repositories.

## Shared operation table across transports

CLI (`docket op`), HTTP (`POST /api/docket/v1/ops/{name}`), and stdio MCP (`docket mcp`) all dispatch through one `OP_SPECS` table. Each entry names the operation, its required right, a one-line summary, and its handler.

Sharing one table prevents drift across interfaces. Adding a new operation requires updating one table rather than syncing three routers. The tradeoff is coarse MCP tool schemas: `tools/list` advertises `{type: "object", additionalProperties: true}` for each operation while individual handlers parse their own fields. Callers consult [CLI and HTTP API reference](../reference/cli-and-http-api.md) for field-level contracts.

## Single-writer SQLite store

In server deployments, the Axum process is the sole writer against a SQLite WAL database protected by a mutex. Both the CLI and the stdio MCP process forward calls to the HTTP server so door enforcement and idempotency checks always run in one place.

Keeping writes serialized inside short transactions guarantees atomic cascades. Accepting a ticket in `review` decrements all dependent blockers inside the same transaction, promoting a parent ticket promotes backlog descendants together, and closing a sprint clears open sprint assignments while recording one event per ticket. The price is write throughput: one serialized writer suits team or agent work tracking, not high-volume event ingestion.

## Fenced claims and lazy lease expiry

Delegating work safely requires knowing that a former holder cannot act after ownership changes. Every claim issues a monotonically increasing `epoch`. Holder operations (`renew`, `release`, `submit`) accept an optional `epoch` and reject stale values with `409 conflict`. Returning a ticket to `ready` or `backlog` preserves `last_epoch` so the next claim receives `epoch + 1`.

Leases (`lease_ms` between 60,000 and 86,400,000 ms) expire lazily. No background sweeper moves lapsed claims back to `ready`; instead, `renew`, `release`, `submit`, and takeover comparisons check `until` against the current clock inside the transaction. Lazy expiry removes scheduler overhead and background lock contention, at the cost of lapsed claims remaining visible as `claimed` in `ticket-list` until someone reclaims them.

Claim limits (`max_live`) count live claims globally across projects while evaluating the cap from the target project's `claim` door grants. A badge's active commitments in one project therefore count against its allowance when claiming in another.

## Stream revocation ordering

When a badge is suspended or a claim door is revoked, claims made *before* that event must be freed, while a fresh claim opened *after* a resolved suspension must survive. Docket records `badge_stream_seq` on each claim and enforces `event.seq > claim.badge_stream_seq` before revoking a claim back to `ready`.

Before executing `claim`, the server performs a best-effort stream poll to advance the stored watermark. If the stream endpoint is temporarily unreachable, the claim proceeds with the previous watermark, erring on the side of qualifying more future events as newer. When `--stream-session-file` or `SAGE_DOCKET_STREAM_SECRET` is configured, a 250 ms background poller keeps revocation latency low.

## Dependencies and parent trees

Dependencies form a directed acyclic graph tracked by an integer counter (`blocked.waiting`) inside the ticket state JSON. Storing the count keeps queue queries fast without recursive edge joins on every read, requiring every write path (filing, promoting, adding dependencies, and accepting) to maintain the count atomically.

Parent links (`kind = "parent"`) form a separate tree with at most one parent per ticket, enforced by a unique partial index. Promoting a backlog parent recursively promotes its backlog descendants breadth-first in one transaction, walking through non-backlog intermediate nodes so deeper backlog children still commit. Non-hierarchical links (`related`, `duplicate_of`) add referential checks without workflow side effects or event rows.

## Doors, guest walls, and separation of duties

Rights are split finely (`read`, `file`, `describe`, `decide`, `plan`, `claim`, `review`, `administer`) so a badge can file or claim work without holding planning or acceptance rights. Scopes restrict rights to `all` or a specific project key (`Project { slug }`). A `channel` scope never satisfies a project check, though it passes unscoped checks such as `project-create` or `/api/docket/v1/stream`.

Above doors sits the guest wall: `Visitor` badges may only read or act on projects created with `audience = "guest"`. Project-addressed calls fail with `403 guest_wall` before doors are evaluated, and list queries filter restricted projects out in memory after SQL pagination. Filtering in memory keeps SQL queries simple at the cost of hidden projects occasionally consuming page slots.

`Owner` and `Chief` badges hold every right implicitly with no `max_live` cap, yet two checks still treat `Owner` specially: only `Owner` may claim a ticket assigned to another badge, and only `Owner` may accept or send back their own submission. Even a `Chief` cannot approve their own work.

## Local-first design boundaries

`sage-docket` is built for single-host loopback and private tailnet operation (`127.0.0.1`, `localhost`, `[::1]`, `*.ts.net`, and `100.x.y.z` `Host` headers). By design, several capabilities remain outside scope:

- **Single SQLite node.** There is no multi-node replication, distributed consensus, or horizontal write scaling.
- **No direct user login.** Authentication, passkeys, and multi-tenant user management live exclusively in `sage-badge`.
- **Snapshot event stream.** `GET /api/docket/v1/stream` returns bounded pages of up to 200 events rather than holding open long-lived push connections or WebSockets; clients poll with `after=<next_seq>`.
- **Bounded response envelopes.** Responses are capped at 32 KiB (`payload_too_large`) with offset-based pagination, trading cursor stability for simple SQL queries.
- **Thin operational telemetry.** The server logs poll failures via tracing and exposes `/health` plus the `events` table, leaving external metrics aggregation to the operator.

## Core invariants

| Invariant | Enforcement mechanism |
| --- | --- |
| Unique project keys and slugs | Pre-checks plus `UNIQUE` constraints |
| One active sprint per project | Unique partial index on `life = 'active'` |
| At most one parent per ticket | Unique partial index on `relations.kind = 'parent'` |
| Monotonic ticket sequences per project | `next_seq` incremented inside filing transaction |
| Acyclic dependency and parent graphs | DFS cycle check before insert |
| Positive blocked counter | `waiting >= 1` validated on state constructors |
| Non-decreasing claim epochs | `last_epoch` preserved across `ready`/`backlog`; takeover increments |
| Causal revocation safety | `event.seq > claim.badge_stream_seq` check |
| Immutable terminal states | `done` and `cancelled` have no outgoing transitions |
| Single-purpose command ids | Request hash comparison in `receipts` table |
| Safe cancellation | Cancel refused while any non-terminal dependent exists |
| Safe project archival | Archive refused while any ticket is `claimed` or `review` |
