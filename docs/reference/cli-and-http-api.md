# CLI and HTTP API reference

This page is the canonical lookup for the `docket` command, the HTTP API, the operation catalogue, data shapes, the ticket state machine, door checks, events, storage, and limits. Behavior is described as implemented in `src/`.

## 1. Conventions

| Item | Definition |
| --- | --- |
| Time | All timestamps are Unix epoch milliseconds (`i64`). |
| Identifiers | Project keys and ticket ids are case-sensitive strings. |
| JSON | Requests and responses are JSON. JSON output is pretty-printed by the CLI. |
| Authentication | `Authorization: Bearer <secret>` on authenticated HTTP requests. |
| Fingerprint | Optional `X-Badge-Fingerprint: <json>` forwarded to the badge office. |
| Idempotency | `Idempotency-Key: <command-id>` header, or a top-level `command_id` string in the payload. Header wins. |
| Errors | `{ "code": <snake_case>, "message": <text> }` with extra fields for door, guest wall, and size errors. |

## 2. CLI

### 2.1 Synopsis

```text
docket [OPTIONS] <COMMAND>

Commands:
  serve  Run the HTTP docket server until Ctrl-C
  ops    List the canonical operation table
  op     Invoke one operation over HTTP
  mcp    Run the stdio MCP server
  help   Print help

Options:
  --url <URL>              Base URL of the docket HTTP server
  --badge-url <BADGE_URL>  Base URL of the badge office
  -h, --help
  -V, --version
```

Global flags:

| Flag | Environment | Default |
| --- | --- | --- |
| `--url` | `SAGE_DOCKET_URL` | `http://127.0.0.1:4296` |
| `--badge-url` | `SAGE_BADGE_URL` | `http://127.0.0.1:4295` |

### 2.2 `docket serve`

```text
docket serve [OPTIONS]

  --bind <BIND>                              default 127.0.0.1:4296
  --db <DB>                                  env SAGE_DOCKET_DB
  --stream-session-file <STREAM_SESSION_FILE>
  --stream-secret <STREAM_SECRET>            env SAGE_DOCKET_STREAM_SECRET
```

Behavior:

1. Resolve the database path: `--db`, else `SAGE_DOCKET_DB`, else `~/.sage/docket/docket.db`, else `.sage/docket/docket.db`.
2. Create the database parent directory when the parent path is non-empty.
3. Open the SQLite store (WAL, `synchronous=NORMAL`, `busy_timeout=5000`, `foreign_keys=ON`, `STRICT` schema).
4. Resolve the optional stream secret: a non-empty trimmed `--stream-secret`, else the contents of `--stream-session-file`.
5. Bind `--bind`, start the axum server, and print `docket server listening on http://<addr>`.
6. If a stream secret exists, start the 250 ms badge-stream poller as badge `system`.
7. Wait for Ctrl-C, then shut down the HTTP server and poller.

The session file is read as text, trimmed, and rejected when empty.

### 2.3 `docket ops`

Prints one line per operation:

```text
<name padded to 22> <right padded to 12> <summary>
```

The table has 34 rows. It is generated from `OP_SPECS` and requires no server or badge.

### 2.4 `docket op`

```text
docket op [OPTIONS] <NAME>

  --json <JSON>                  default {}
  --command-id <COMMAND_ID>
  --session-file <SESSION_FILE>  env SAGE_DOCKET_SESSION_FILE
```

Sends `POST {url}/api/docket/v1/ops/{NAME}` with the JSON body, an optional `Idempotency-Key` header, and the bearer secret. Without a session file, no `Authorization` header is sent.

Session file resolution: `--session-file`, then `SAGE_DOCKET_SESSION_FILE`, then `SAGE_BADGE_SESSION_FILE`. The file must contain a non-empty trimmed secret.

### 2.5 `docket mcp`

```text
docket mcp [OPTIONS]

  --session-file <SESSION_FILE>  env SAGE_DOCKET_SESSION_FILE
```

Requires a session file; missing it is a CLI error. Runs a line-delimited JSON-RPC 2.0 server on stdin/stdout and forwards operations to the docket HTTP server.

### 2.6 External-subcommand fallback

`docket <op-name> [args]` is equivalent to `docket op <op-name> [args]`. The fallback accepts:

- `--json <value>` or `--json=<value>`
- `--command-id <value>` or `--command-id=<value>`
- `--session-file <path>` or `--session-file=<path>`

Any other argument is an error. Global flags such as `--url` must appear before the external operation name.

### 2.7 Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Success |
| `1` | `DocketError` other than `BadgeUnavailable` or `Io` (domain, door, guest wall, validation, conflict, storage, serialization) |
| `2` | CLI usage/transport, `BadgeUnavailable`, `Io`, or a non-`DocketError` `anyhow` error |

Errors print to stderr as `docket: <message>`.

## 3. HTTP API

### 3.1 Routes

| Method | Path | Authentication | Success body |
| --- | --- | --- | --- |
| `GET` | `/health` | none | `{"ok":true,"service":"docket"}` |
| `GET` | `/api/docket/v1/ops` | none | `{"ops":[{"name","right","summary"}]}` |
| `POST` | `/api/docket/v1/ops/{name}` | bearer + badge check | Operation result (JSON) |
| `GET` | `/api/docket/v1/stream?after=<seq>&limit=<n>` | bearer + badge check + unscoped `read` | `{"events":[...],"next_seq":<n>}` or SSE |

### 3.2 Operation request processing

For `POST /api/docket/v1/ops/{name}`:

1. `Authorization` must parse as `Bearer <non-empty>`. Otherwise `401 unauthorized`.
2. Optional `X-Badge-Fingerprint` is interpreted as JSON and attached to the badge client. Invalid JSON is ignored.
3. `BadgeClient::check` calls the badge office. Failures map to `badge_unavailable`, `unauthorized`, or `forbidden`.
4. The request body is read with a 1,048,576-byte limit. A read failure is `400 bad_request`.
5. Whitespace-only bodies become `{}`. Invalid JSON is `400 bad_request` with `invalid JSON body`.
6. Command id: `Idempotency-Key` header (trimmed, non-empty), else payload `command_id` (string, trimmed, non-empty).
7. Unknown operation names return `404 not_found` (`unknown operation: {name}`).
8. For `claim`, a badge-stream poll runs once, best-effort. The stored `badge_stream_seq` is merged into the caller's `current_stream_seq`.
9. Dispatch runs with the server clock.
10. Success returns HTTP `200` with the JSON result. Errors use the mapping in section 3.4.

All routes apply:

- Host allowlist: if a `Host` (or URI authority) is presented, the hostname must be `localhost`, `127.0.0.1`, `[::1]`, end with `.ts.net`, or be an IPv4 `100.x.y.z` (exactly four octets). Otherwise `403 forbidden`. If no host is presented, the request is allowed.
- Response headers: `x-content-type-options: nosniff`, `x-frame-options: DENY`, `referrer-policy: no-referrer`, `content-security-policy: default-src 'self'; script-src 'none'`.
- Error messages redact the bearer token by replacing it with `[redacted]`.

### 3.3 Event stream

`GET /api/docket/v1/stream`:

| Parameter | Type | Default | Bound |
| --- | --- | --- | --- |
| `after` | integer | `0` | Events with `seq > after` |
| `limit` | integer | `50` | Capped at `200` |

Authentication and the unscoped `read` right are required. The response is built from the `events` table, ordered by `seq` ascending.

Without `Accept: text/event-stream`:

```json
{"events":[...],"next_seq":<max event seq, or after when empty>}
```

With `Accept: text/event-stream`, the response is a finite SSE snapshot:

```text
event: docket
data: <TicketEvent JSON>

```

It sets `content-type: text/event-stream` and `cache-control: no-store`. The stream is not a long-lived subscription; clients call again with the last `next_seq` as `after`.

### 3.4 Errors

| Code | HTTP status | Typical cause |
| --- | --- | --- |
| `bad_request` | 400 | Missing/invalid fields, invalid JSON, unreadable body, self-block relation |
| `validation_error` | 400 | Invalid project key, ticket id, priority, address, lease, labels, slug, sprint name |
| `serialization_error` | 400 | JSON serialization/deserialization failure inside an operation |
| `unauthorized` | 401 | Missing bearer, badge credential refusal |
| `forbidden` | 403 | Assignee gate, no self-review, host refusal |
| `door_closed` | 403 | Missing `docket:<right>` grant; body adds `door` and `detail` |
| `guest_wall` | 403 | `Visitor` badge on a non-guest project; body adds `audience` and `badge` |
| `not_found` | 404 | Unknown project/ticket/sprint/operation |
| `conflict` | 409 | Duplicate key/slug, illegal state transition, stale epoch, cycle, max_live, command-id payload mismatch |
| `payload_too_large` | 413 | JSON output exceeds 32,768 bytes; body adds `limit` and `actual` |
| `storage_error` | 500 | SQLite error |
| `io_error` | 500 | I/O error |
| `badge_unavailable` | 503 | Badge office unreachable, timeout, non-JSON response, or HTTP 5xx |

## 4. Operation catalogue

All operations are dispatched by `ops::dispatch`. The right column is declared in `OP_SPECS`; the handler additionally applies project scope and, for tickets, the guest wall.

### 4.1 Project operations

| Operation | Right | Accepted payload | Result |
| --- | --- | --- | --- |
| `project-create` | `administer` (unscoped) | `key` (or `project`), `slug`, `title`, `audience` (`in_house` default, `guest`) | `Project` |
| `project-list` | `read` (unscoped, then per-project visibility) | `life` (`active`/`archived`, optional) | `{"projects":[Project]}` |
| `project-show` | `read` on the project | `key` (or `project`) | `Project` |
| `project-archive` | `administer` on the project | `key` (or `project`) | `Project` |

Rules:

- `ProjectKey` must match `^[A-Z][A-Z0-9]{1,9}$` (2–10 bytes).
- `slug` is 1–64 bytes of lowercase ASCII letters, digits, `-`, `_`.
- `title` is 1–200 bytes and non-empty after trimming.
- `audience` is immutable after creation. `Visitor` callers cannot create `in_house` projects.
- Archive is refused while any ticket in the project is `claimed` or `review`. Archiving an already archived project succeeds and updates `updated_at`.
- Archived projects cannot accept new tickets or claims.
- `project-list` filters out guest-wall-blocked projects and projects on which the caller lacks `read`.

### 4.2 Ticket core operations

| Operation | Right | Accepted payload | Result |
| --- | --- | --- | --- |
| `ticket-file` | `file` on the project; `decide` too when `commit:true` | `project` (or `key`), `title`, `description` (default `""`), `plan` (default `""`), `priority` (default `0`), `labels`, `assignee`, `sprint`, `commit` (default `false`), `blockers` | `Ticket` |
| `ticket-show` | `read` on the ticket's project | `id` (or `ticket_id`) | `Ticket` |
| `ticket-list` | `read` on the project, or unscoped `read` plus visibility filtering | `project`, `state`, `holder`, `assignee`, `sprint`, `label`, `limit`, `offset` | `{"tickets":[Ticket]}` |
| `ticket-history` | `read` on the ticket's project | `id` (or `ticket_id`), `limit` (default 50) | `{"events":[TicketEvent]}` |
| `ticket-describe` | `describe` on the ticket's project | `id`, `title`, `description`, `labels` | `Ticket` |
| `ticket-plan` | `plan` on the ticket's project | `id`, `plan`, `priority`, `sprint` (omit to leave unchanged; `null` to clear) | `Ticket` |
| `ticket-decide` | `decide` on the ticket's project | `id`, `assignee` (omit to leave unchanged; `null` to clear) | `Ticket` |
| `ticket-link` | `describe` on the `from` ticket's project | `from` (or `from_id`), `kind`, `to` (or `to_id`) | `Relation` |
| `ticket-unlink` | `describe` on the `from` ticket's project | `from`, `kind`, `to` | `{"from","kind","to","removed":true}` |

Ticket-file rules:

- `title` is 1–200 bytes; `description` and `plan` are <= 16,384 bytes.
- Labels are <= 32; each is trimmed, lowercased, must be 1–40 bytes; duplicates collapse; output is sorted.
- `assignee` sets the initial assignee. Non-owner claims are restricted to that badge.
- `sprint` resolves by sprint id or name and must be `planned` or `active`.
- Blockers are deduplicated. Open blockers are those not `done`/`cancelled`.
- State: `commit:false -> backlog`; `commit:true` with open blockers `-> blocked{waiting:n}`; otherwise `ready`.
- `ticket-list` filters: `state` matches `state_kind`; `holder` matches the recorded claim holder; `assignee` exact; `sprint` matches id or name; `label` matches a lowercased label. Ordering is `seq ASC`.
- `ticket-history` returns events ordered by `seq ASC`, capped by `limit` (store cap 200).
- `ticket-link` rules: no self-relation; at most one `parent` per `from`; parent cycles refused; `duplicate_of` requires same project.

### 4.3 Ticket flow operations

| Operation | Right | Accepted payload | Result |
| --- | --- | --- | --- |
| `promote` | `decide` on the ticket's project | `id` (or `ticket_id`) | Primary `Ticket` fields plus `tickets` array |
| `shelve` | `decide` on the ticket's project | `id` | `Ticket` |
| `cancel` | `decide` on the ticket's project | `id`, `reason` (default `""`) | `Ticket` |
| `dep-add` | `plan` on the blocked ticket's project | `blocker` (or `blocker_id`), `blocked` (or `blocked_id`) | `Dependency` |
| `claim` | `claim` on the ticket's project | `id`, `lease_ms` (default `600000`) | `Ticket` |
| `renew` | `claim` on the ticket's project | `id`, `epoch` (optional), `lease_ms` (default `600000`) | `Ticket` |
| `release` | `claim` on the ticket's project | `id`, `epoch` (optional) | `Ticket` |
| `submit` | `claim` on the ticket's project | `id`, `epoch` (optional), `build_id` (or `build`, optional) | `Ticket` |
| `ticket-status` | `claim` on the ticket's project | `id`, `note` (required) | `TicketEvent` fields plus `id` and `note` |
| `build-link` | `claim` on the ticket's project | `id`, `build_id` (required) | `Ticket` |
| `accept` | `review` on the ticket's project | `id` | `Ticket` |
| `send-back` | `review` on the ticket's project | `id`, `reason` (default `""`) | `Ticket` |

Rules:

- `promote`: target must be `backlog`. Open blockers lead to `blocked{waiting:n}`, otherwise `ready`. Traversal follows `relations` rows with `kind='parent'` whose `to_id` is the promoted ticket; Backlog descendants promote breadth-first. The response merges the primary ticket's fields at top level with a `tickets` array of all promoted tickets.
- `shelve`: `ready` or `blocked` returns to `backlog`, preserving `last_epoch`.
- `cancel`: permitted from `backlog`, `blocked`, `ready`, `claimed`, or `review`; refused if any non-terminal ticket depends on it. Cancelling a claimed ticket has no holder check.
- `dep-add`: `blocker != blocked`; blocked must be `backlog`, `blocked`, or `ready`; duplicate edges and cycles are refused. An open blocker moves `ready -> blocked{waiting:1}`, increments an existing `blocked` counter, and leaves `backlog` unchanged.
- `claim`: project must be `active`; assignee gate applies unless the caller is `Owner`; `max_live` applies unless the caller is `Owner`/`Chief` or already holds a live claim on this ticket. Lease must be 60,000–86,400,000 ms.
- `renew`/`release`/`submit`: holder must match; optional epoch must match; claim must be live (`until > now`). `submit` may record `build_id`.
- `ticket-status`/`build-link`: caller must hold a live claim; both update `updated_at`.
- `accept`: state must be `review`; submitter cannot accept unless `Owner`; dependents resolve in the same transaction.
- `send-back`: state must be `review`; submitter cannot send back unless `Owner`; result is `ready{last_epoch: review.epoch}`.

### 4.4 Sprint operations

| Operation | Right | Accepted payload | Result |
| --- | --- | --- | --- |
| `sprint-plan` | `administer` on the project | `project`, `name` (or `sprint`), `goal` (default `""`) | `Sprint` |
| `sprint-start` | `administer` on the project | `project`, `name` (or `sprint`) | `Sprint` |
| `sprint-close` | `administer` on the project | `project`, `name` (or `sprint`) | `Sprint` |
| `sprint-drop` | `administer` on the project | `project`, `name` (or `sprint`) | `Sprint` |
| `sprint-list` | `read` on the project | `project` | `{"sprints":[Sprint]}` |
| `sprint-show` | `read` on the project | `project`, `name` (or `sprint`, or id) | `Sprint` |

Rules:

- Sprint id is `"{project}-{name}"`. `(project, name)` is unique; `id` is a primary key.
- Sprint name must be non-empty after trimming; goal <= 16,384 bytes.
- Lifecycle: `planned -> active -> closed`; `planned -> dropped`. Starting requires `planned`; closing requires `active`; dropping requires `planned` with zero referencing tickets. At most one `active` sprint per project (unique partial index).
- `sprint-close` clears `sprint` on all non-`done`/non-`cancelled` tickets, writes `ticket.sprint_closed` for each, and sets `closed_at`.
- `sprint-list` orders by `created_at ASC, name ASC`.
- Sprint lookup by `name` or `id`.

### 4.5 Query operations

| Operation | Right | Accepted payload | Result |
| --- | --- | --- | --- |
| `queue` | `read` on the project | `project`, `assignee` (optional), `limit` | `{"tickets":[Ticket]}` |
| `needs` | unscoped `read`, then visibility filtering | `limit` | `{"tickets":[Ticket]}` |
| `search` | `read` on the project, or unscoped `read` plus visibility filtering | `query` (required), `project` (optional), `limit` | `{"tickets":[Ticket]}` |

Rules:

- `queue` selects `ready` tickets. With `assignee`, it includes `assignee IS NULL OR assignee = <badge>`. Ordering treats priority `0` as last: `CASE WHEN priority = 0 THEN 5 ELSE priority END ASC, seq ASC`.
- `needs` selects tickets where `claim_holder = <badge>` OR (`state_kind = 'review'` AND `submitter != <badge>`), ordered by `seq ASC`.
- `search` uses FTS5 over `title`, `description`, `plan`, and `labels`. Each whitespace token is reduced to alphanumeric/underscore/hyphen characters, quoted, and joined with `AND`. If no token contains an alphanumeric character, the result is empty. Ordering is `seq ASC`.
- `limit` defaults to 50 and is capped at 200 in the store. `queue`/`needs`/`search` return an empty list when `limit` resolves to `0`.

## 5. Data shapes

### 5.1 Identifiers and enums

| Type | Shape | Validation |
| --- | --- | --- |
| `ProjectKey` | uppercase string | 2–10 bytes; first `A-Z`; rest `A-Z0-9` |
| `TicketId` | `<ProjectKey>-<n>` | `n` is a positive integer without leading zeros |
| `BadgeId` | string | trimmed non-empty, <= 128 bytes, no ASCII control characters |
| `Audience` | `in_house`, `guest` | `Audience::parse` |
| `ProjectLife` | `active`, `archived` | `ProjectLife::parse` |
| `BadgeKind` | `owner`, `chief`, `manager`, `member`, `session`, `worker`, `reviewer`, `visitor` | `parse_badge_kind` |
| `Priority` | numeric `0..=4` or name `none`/`urgent`/`high`/`medium`/`low` | Stored as 0–4 |
| `RelationKind` | `parent`, `related`, `duplicate_of` | `RelationKind::parse` |
| `SprintLife` | `planned`, `active`, `closed`, `dropped` | `SprintLife::parse` |
| `DoorScope` | `all`; `project { slug }`; `channel { slug }` | Parsed from badge doors |

### 5.2 `Project`

```text
key, slug, title, audience, life, created_at, updated_at
```

### 5.3 `Ticket`

```text
id, project, seq, title, description, plan, priority, labels,
state, assignee, sprint, build_id, created_by, created_at, updated_at
```

`assignee`, `sprint`, and `build_id` are nullable. `state` is a tagged object (section 6). `labels` is an array of strings.

### 5.4 `TicketEvent`

```text
seq, ticket, at, actor, kind, payload
```

`seq` is the SQLite autoincrement row id. `payload` is arbitrary JSON; for state-changing events it is usually the full ticket.

### 5.5 `Sprint`

```text
id, project, name, goal, life, started_at, closed_at, created_at
```

`started_at` and `closed_at` are nullable.

### 5.6 `Relation` and `Dependency`

```text
Relation:   from, kind, to, created_by, created_at
Dependency: blocker, blocked, created_by, created_at
```

## 6. Ticket state machine

### 6.1 State objects

State is serialized with a `state` tag and snake_case variant names:

| State | Fields |
| --- | --- |
| `backlog` | `last_epoch: u64` |
| `blocked` | `waiting: u32` (>= 1), `last_epoch: u64` |
| `ready` | `last_epoch: u64` |
| `claimed` | `holder: BadgeId`, `epoch: u64`, `until: i64`, `badge_stream_seq: i64` |
| `review` | `submitter: BadgeId`, `epoch: u64` |
| `done` | `accepted_by: BadgeId` |
| `cancelled` | `by: BadgeId`, `reason: String` |

`TicketState::last_epoch()` returns 0 for `done` and `cancelled`.

### 6.2 Allowed transitions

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

`done` and `cancelled` accept no edge. `machines::next_machine_state` and `machines::TLA_ALLOWED_EDGES` are checked bidirectionally in unit tests.

### 6.3 Epoch and lease rules

| Operation | Precondition | Effect |
| --- | --- | --- |
| claim from `ready` | lease valid | `epoch = last_epoch + 1`, `until = now + lease_ms`, `badge_stream_seq = stream_seq` |
| claim own live claim | holder and `until > now` | same epoch, new `until`, `badge_stream_seq = max(old, stream_seq)` |
| claim lapsed claim | `until <= now` | `epoch + 1`, new holder/until/stream_seq |
| claim foreign live claim | — | conflict |
| renew | holder, optional epoch match, live | new `until`, same epoch and stream_seq |
| release | holder, optional epoch match, live | `ready { last_epoch = claim.epoch }` |
| submit | holder, optional epoch match, live | `review { submitter = holder, epoch }` |
| expire | `until <= now` | `ready { last_epoch = claim.epoch }` |
| revoke | `event_seq > claim.badge_stream_seq` | `ready { last_epoch = claim.epoch }` |
| accept | `review` | `done { accepted_by }`; resolves dependents |
| send-back | `review` | `ready { last_epoch = review.epoch }` |
| cancel | non-terminal state | `cancelled { by, reason }` |

A stale supplied epoch is a conflict. A lapsed claim is never renewed, released, or submitted; it must be re-claimed.

## 7. Doors

### 7.1 Rights and service name

`SERVICE_NAME = "docket"`. Door error names are `docket:<right>`.

| Right | String |
| --- | --- |
| Read | `read` |
| File | `file` |
| Describe | `describe` |
| Decide | `decide` |
| Plan | `plan` |
| Claim | `claim` |
| Review | `review` |
| Administer | `administer` |

### 7.2 Evaluation

| Rule | Behavior |
| --- | --- |
| Superuser | `Owner` and `Chief` implicitly hold every right, scoped or unscoped |
| Ordinary kinds | `manager`, `member`, `session`, `worker`, `reviewer`, `visitor` receive only explicit grants |
| Project check | A grant matches when the right matches and the scope is `all` or `project` with slug equal to the project key |
| Unscoped check | Any grant with the matching right matches, regardless of scope; `channel` grants pass unscoped checks |
| Claim limit | `Owner`/`Chief` unlimited; otherwise the maximum `max_live` among matching `claim` grants on the project; no numeric bound when none is supplied |
| Guest wall | `Visitor` is refused on projects whose audience is not `guest` |
| Assignee gate | Non-`Owner` callers cannot claim a ticket assigned to a different badge |
| Review separation | Submitter cannot accept or send back unless `Owner` |

### 7.3 Check placement by operation

| Operation group | Project check |
| --- | --- |
| `project-create` | unscoped `administer` |
| `project-list` | unscoped `read`, then per-project filtering |
| `project-show`, `project-archive`, `queue`, sprint list/show | project being addressed |
| `ticket-file` | project being filed into |
| `ticket-show`, `ticket-history`, `ticket-describe`, `ticket-plan`, `ticket-decide`, `promote`, `shelve`, `cancel`, `claim`, `renew`, `release`, `submit`, `ticket-status`, `build-link`, `accept`, `send-back` | ticket's project |
| `ticket-list` | `ticket-list` with `project`: that project; without `project`: unscoped `read`, then per-ticket filtering |
| `dep-add` | blocked ticket's project |
| `ticket-link`/`ticket-unlink` | `from` ticket's project; both tickets are guest-wall checked |
| `needs`, `search` without `project` | unscoped `read`, then per-ticket filtering |
| `search` with `project` | that project |
| Event stream | unscoped `read`; no project or guest-wall filtering |

All ticket-addressing operations check the guest wall before the door.

## 8. Badge-office contract

### 8.1 Check request

```http
POST {badge_url}/api/badge/v1/check
Authorization: Bearer <secret>
X-Badge-Fingerprint: <json>   (optional)
Content-Type: application/json

{"service":"docket"}
```

Client timeouts: 10 seconds total, 5 seconds connect.

### 8.2 Caller parsing

Accepted response forms:

- `{ "badge": { "id", "kind", "handle" }, "session": ..., "doors": [...] }`
- the same inside a `{ "ok": true, "result": ... }` envelope
- `"badge": "<string>"`, treated as a badge id with kind `visitor` and no handle

Door parsing:

- Only doors with `service == "docket"` are retained.
- `right` is required.
- `scope` may be `"all"`, `"project"`, `"channel"`, or an object with `kind`/`type` of `all`/`project`/`channel`. A project/channel slug is read from `scope` or the door using `slug`, `project_slug`, `project`, `channel_slug`, or `channel`.
- `max_live` is retained when it is a non-negative integer that fits `u32`.
- Doors that fail parsing are skipped.

### 8.3 Refusal mapping

| Badge response | Docket error |
| --- | --- |
| 401, or refusal code in `session_not_live`, `missing_credential`, `invalid_credential`, `bad_credential`, `unknown_session` | `unauthorized` |
| 403, or any refusal code below 500 | `forbidden` |
| HTTP 5xx, transport failure, timeout, invalid JSON, malformed caller | `badge_unavailable` |
| Malformed caller with no `badge` / `badge.id` / `badge.kind` | `badge_unavailable` |

Refusal details combine `code`, `cause`, and `fix: <fix>` when present. Secrets are replaced with `[redacted]`.

### 8.4 Stream request and parsing

```http
GET {badge_url}/api/badge/v1/stream?after=<seq>&limit=<n>
Authorization: Bearer <secret>
```

Accepted responses: a bare event array, `{events, next_seq}`, or a `result` envelope. Each event requires a `badge` (string or object with `id`/`badge`/`badge_id`). `seq` defaults to 0, `at` falls back to `ts`/`timestamp` (integer or numeric string), kind defaults to `""`, payload defaults to `null`. `next_seq` defaults to the maximum event sequence, or `after` when empty.

### 8.5 Revocation logic

| Event kind | Revokes |
| --- | --- |
| `badge.suspended` | Claims held by the event badge, where `event.seq > claim.badge_stream_seq` |
| `badge.retired` | Same |
| `door.revoked` | Same, only when payload `service == "docket"` and `right` is absent or `"claim"` |
| Other | No claims; watermark still advances |

The stored watermark is `max(previous, event.seq)`. The server poller advances it after each poll to `max(after, next_seq, all event seqs)`.

## 9. MCP

Transport: line-delimited JSON-RPC 2.0 over stdin/stdout.

| Method | Result |
| --- | --- |
| `initialize` | `protocolVersion` (echoed from params or `2024-11-05`), `capabilities.tools.listChanged = false`, `serverInfo` `{name:"sage-docket", version:<crate>}` |
| `ping` | `{}` |
| `tools/list` | `{tools:[{name, description, inputSchema:{type:"object", additionalProperties:true}}]}` filtered by unscoped rights |
| `tools/call` | `{content:[{type:"text",text:<json>}], structuredContent:<json>, isError:false}`; tool errors use `isError:true` and `{code,cause,fix}` |
| `notifications/*` | No response |
| Unknown method | JSON-RPC error `-32601` |
| Missing method | JSON-RPC error `-32600` |
| Invalid JSON | JSON-RPC error `-32700` (stdio loop) |
| Badge check failure on `tools/list` | JSON-RPC error `-32000` |
| Missing tool name | `invalid_params` tool result |

Tool name resolution accepts `params.name`, `params.tool`, or top-level `name`. Arguments come from `arguments`, `input`, `args`, or `payload`, defaulting to `{}`. A command id comes from `command_id`, `commandId`, `idempotency_key`, or `idempotencyKey` at the params level or inside the arguments object (removed from the payload when lifted).

The stdio server re-checks the badge office for `tools/list` and before each `tools/call`, then forwards the call over HTTP with the session bearer secret.

## 10. Storage

### 10.1 Database settings

| Setting | Value |
| --- | --- |
| Journal mode | WAL |
| Synchronous | NORMAL |
| Busy timeout | 5,000 ms |
| Foreign keys | ON |
| Table style | `STRICT` |
| Creation | `CREATE TABLE IF NOT EXISTS` and `CREATE INDEX IF NOT EXISTS` |

### 10.2 Tables

| Table | Columns / notes |
| --- | --- |
| `meta` | `key` primary key, `value`; stores `badge_stream_seq` and arbitrary metadata |
| `projects` | `key` PK, unique `slug`, `title`, `audience` check, `life` check, `next_seq >= 1`, times |
| `sprints` | `id` PK, `project` FK, `name`, `goal`, `life` check, `started_at`, `closed_at`, `created_at`, unique `(project,name)` |
| `tickets` | `id` PK, `project` FK, `seq`, title/description/plan, `priority` 0–4, `labels_json`, `state_json`, generated `state_kind`/`claim_holder`/`claim_until`, `assignee`, `sprint` FK, `build_id`, `created_by`, times, unique `(project,seq)` |
| `deps` | `(blocker,blocked)` PK, both FKs with cascade delete, `created_by`, `created_at`, `blocker <> blocked` check |
| `relations` | `(from_id,kind,to_id)` PK, both FKs with cascade delete, `created_by`, `created_at`, `from_id <> to_id` check, kind check |
| `events` | `seq` autoincrement PK, `ticket` FK cascade, `at`, `actor`, `kind`, `payload_json` |
| `receipts` | `command_id` PK, `op`, `actor`, `request_hash`, `response_json`, `created_at` |
| `tickets_fts` | FTS5 over `title`, `description`, `plan`, `labels`; `id` and `project` unindexed; `unicode61` tokenizer |

### 10.3 Indexes and triggers

- `idx_sprints_one_active`: unique partial on `sprints(project) WHERE life = 'active'`.
- `idx_relations_one_parent`: unique partial on `relations(from_id) WHERE kind = 'parent'`.
- `idx_tickets_project_state` on `(project, state_kind, priority, seq)`.
- Partial indexes on `claim_holder`, `sprint`, and `assignee`.
- `idx_deps_blocked`, `idx_relations_to`, `idx_events_ticket`.
- `tickets_ai` (insert), `tickets_ad` (delete), `tickets_au` (update) keep `tickets_fts` synchronized.

### 10.4 Receipts

For a write operation with a command id:

- `request_hash = "{op}:{badge}:{payload_json}"`.
- Existing receipt with the same hash: return `response_json` (after the 32 KiB check).
- Existing receipt with a different hash: `409 conflict`, `command_id reused with different payload`.
- New receipt: inserted with `ON CONFLICT(command_id) DO NOTHING` after successful execution.

Read operations do not read or write receipts.

### 10.5 Events written

State-changing operations append events. Observed kinds:

| Kind | Written by |
| --- | --- |
| `ticket.filed` | `file_ticket` |
| `ticket.described` | `describe_ticket` |
| `ticket.planned` | `plan_ticket` |
| `ticket.decided` | `decide_ticket` |
| `ticket.promoted` | `promote_ticket` (target and cascaded children) |
| `ticket.shelved` | `shelve_ticket` |
| `ticket.cancelled` | `cancel_ticket` |
| `ticket.dep_added` | `add_dep` |
| `ticket.dep_resolved` | `accept_ticket` (per dependent) |
| `ticket.claimed` | `claim_ticket` |
| `ticket.renewed` | `renew_ticket` |
| `ticket.released` | `release_ticket` |
| `ticket.submitted` | `submit_ticket` |
| `ticket.status` | `update_ticket_status` |
| `ticket.build_linked` | `link_build` |
| `ticket.accepted` | `accept_ticket` |
| `ticket.sent_back` | `send_back_ticket` |
| `ticket.claim_expired` | `sweep_expired_claims` |
| `ticket.claim_revoked` | `revoke_claims_for_badge` |
| `ticket.sprint_closed` | `close_sprint` (per cleared ticket) |

`add_relation`, `remove_relation`, project operations, and sprint plan/start/drop do not append event rows.

## 11. Limits

| Limit | Value | Enforced in |
| --- | --- | --- |
| Request body | 1,048,576 bytes | `server::MAX_REQUEST_BODY_BYTES` |
| JSON output | 32,768 bytes | `ops::dispatch` |
| Page default | 50 | `DEFAULT_PAGE_LIMIT` |
| Page max | 200 | `MAX_PAGE_LIMIT` |
| Stream limit default | 50 | `server::DEFAULT_STREAM_LIMIT` |
| Stream limit max | 200 | `MAX_PAGE_LIMIT` |
| Title | 200 bytes | `validate_title` |
| Description / plan / sprint goal | 16,384 bytes | `validate_text`, `plan_sprint` |
| Labels | 32; each 1–40 bytes | `normalize_labels` |
| Slug | 64 bytes | `validate_slug` |
| Lease | 60,000–86,400,000 ms | `validate_lease_ms` |
| Project key | 2–10 bytes | `ProjectKey::parse` |
| Badge id | 128 bytes | `BadgeId::parse` |

## 12. Tests and checks

```sh
CARGO_BUILD_JOBS=1 cargo test --offline -- --test-threads=1
CARGO_BUILD_JOBS=1 cargo clippy --offline --all-targets -- -D warnings
cargo fmt --check
```

The end-to-end suite reads `SAGE_BADGE_BIN`; its fallback looks up `badge` on `PATH`.
