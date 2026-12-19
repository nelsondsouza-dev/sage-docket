# Architecture and invariants

`sage-docket` is deliberately incomplete as a standalone system. It stores projects, tickets, sprints, and events, but it refuses to authenticate anyone itself. Every operation asks the badge office who the caller is and which docket doors they hold. That single decision shapes almost everything else in the design: the fail-closed request path, the field-level door model, the revocation watermark, and the decision to keep the HTTP server as the only writer.

## Identity lives elsewhere

The badge office owns registration, sessions, device binding, audience assignment, and door issuance. Docket owns work state. The boundary is therefore not a login form or a user table; it is one check request and one event stream. If the badge office cannot answer, docket answers nothing. That is the meaning of fail-closed here: an unreachable authority produces `badge_unavailable` before the payload is even parsed, so a malformed body can never be used to probe parser behavior while disconnected from the authority.

The benefit is a clean separation of concerns. Revoking a person, suspending a badge, or removing a door happens in the badge office, and docket learns of it twice: immediately on the next check, which returns the caller's current doors, and retrospectively through the stream, which can free claims the person already holds. The cost is availability coupling. Docket's uptime is bounded by the badge office's uptime for every authenticated operation, mitigated only by the unauthenticated health and catalogue endpoints.

The check response parser is tolerant — it accepts string or object badges, several session spellings, and several scope spellings. That tolerance is a compatibility posture toward an office whose wire shape is owned elsewhere. It also means docket's contract with the office is defined by what docket can parse, not by a schema in this repository.

## One operation table, three transports

CLI, HTTP, and MCP are three faces of one dispatcher. The operation name, its required right, its summary, and its handler live together in `OP_SPECS`. The MCP tool advertisement is derived from that table filtered by the caller's rights; the CLI prints the same table; the HTTP catalogue returns it. Authorization is then re-checked inside dispatch for every call, whatever the transport.

This arrangement exists to prevent surface drift. If a fourth transport were added tomorrow, it would still have to name an operation from the table, and dispatch would still enforce the door, the guest wall, and the state machine. The tradeoff is granularity. The table records only a name, a right, and a summary; payloads are parsed per handler with small local helpers. That keeps the single source of truth thin and lets each handler evolve its own fields — at the price of no machine-readable per-operation schema. MCP clients therefore receive `{type:"object", additionalProperties:true}` and must consult the reference for fields.

## The server is the writer

In deployment, the axum server is the single writer. The CLI is a thin HTTP client, and the stdio MCP process re-checks the badge and forwards calls over HTTP so that the server remains the door enforcer. Direct library use against a `DocketStore` exists for tests and embedding, and the pure MCP handler exists for hosts that already hold a store. Both still pass through the same dispatcher.

Writing is serialized by design: one SQLite connection behind a mutex, WAL journaling, and short transactions that pair each state change with its event row. Cascades — review acceptance resolving dependents, promote walking a parent tree, sprint close clearing tickets — happen inside the initiating transaction. A reader never observes half a cascade. The price is throughput: a single connection is a deliberate bottleneck, appropriate for a work tracker and inappropriate for a high-write telemetry service. The in-process broadcast channel hints at a push-stream design that was not adopted; the HTTP stream reads the durable table instead, which keeps the event log authoritative and makes the channel advisory at best.

## Fenced claims and the meaning of an epoch

Work in docket is only safe to delegate if ownership can change hands without the previous owner still believing they own it. The claim epoch is the fencing token that makes that belief testable. Each takeover — from `ready`, or from a lapsed claim — increments the epoch. Holder-scoped operations accept an optional epoch and refuse a stale one. The state preserves `last_epoch` across returns to `ready` and `backlog` precisely so that the next claim's epoch is strictly greater than any epoch a previous holder could still present.

The lease is the other half of the mechanism. A claim is not ownership until reviewed; it is a time-boxed promise (`until`), bounded between one minute and one day. Expiry is lazy: nothing sweeps leases in the background, so a lapsed claim remains visibly `claimed` until someone reclaims it or a sweep runs. Liveness therefore matters only at the moment of use — renew, release, submit, and takeover all compare `until` against the current clock inside the transaction. Queue views, which show only `ready` tickets, simply omit lapsed work until it is claimed again. That is a simplicity tradeoff: no scheduler, no clock-watching thread, but also no prompt reclaim visibility.

Guard conditions that look redundant — holder match, epoch match, lease liveness — are layered because each answers a different failure. Holder match stops a stranger. Epoch match stops the previous holder after a takeover. Liveness stops the legitimate holder after their promise lapses. `max_live` adds a fourth consideration: even a legitimate holder may hold only so many simultaneous promises, bounded by the badge office's grant. The bound is computed from the claim-door grant for the ticket's project while live claims are counted globally, which means a badge's commitments in one project consume allowance granted for another. That cross-project interaction is a consequence, not an accident, of counting people rather than project-scoped resources.

## Revocation without retroactive surprises

Suspension is the hard case for any distributed claim system. If a badge is suspended at sequence 100, and a ticket was claimed at sequence 99, the claim should die. If the same ticket was claimed at sequence 101 — after the suspension was processed and presumably resolved — the old event must not kill the new claim. `ConsumerFreesOnlyEarlierClaims` encodes exactly that ordering: a revocation frees a claim only when the event's sequence is strictly greater than the sequence recorded at claim time.

The recorded sequence is the subtle part. The claim path settles pending stream events and merges the watermark before dispatch, best-effort, so the sequence stamped on a new claim is as fresh as the stream allows. When settlement fails, the claim proceeds with an older watermark. That leans toward safety in one direction — more events qualify as "later" — and toward delay in the other, because revocations already known to the office may not yet be known to the server. The poller, which runs when a stream secret is configured, is what makes ordering prompt rather than opportunistic.

The door-revocation event carries its own filter: service `docket` and either no right or the `claim` right. Revoking an unrelated door, or another service's claim door, must not disturb docket work. Badge-level events (`suspended`, `retired`) are unfiltered because they concern the person rather than a permission.

## Dependencies as counts, parents as trees

Two graph structures organize tickets, and they are kept deliberately separate. Dependencies are a directed acyclic graph whose semantics live in a counter: `blocked.waiting` counts open blockers. The counter is maintained incrementally — added by `dep-add`, decremented by acceptance, recomputed at file and promote time from the actual edge set. Storing the count in the state object makes queue and state queries cheap, but it makes every writer responsible for keeping the cache honest. Promote recomputes from edges; acceptance decrements from edges; filing computes from edges. The invariant `waiting >= 1` while `blocked` is what makes those paths agree.

Parents form a tree per ticket at most one parent, enforced by a unique partial index, with cycle detection at link time. The tree exists for one purpose: committing a parent commits its backlog descendants. Promote walks that tree breadth-first in the same transaction, skipping children that are not in `backlog` but continuing through them to their own children. The asymmetry — traversal continues through ineligible nodes — keeps the cascade predictable: eligibility is about the child's state, reachability is about the tree.

Relations that are neither parents nor dependencies (`related`, `duplicate_of`) are annotations. They carry the same referential integrity but no workflow consequence. That they emit no events is consistent with their role: the event log records ticket lifecycle, not the full graph's history. Whether that omission is a gap or a feature depends on whether an auditor needs to reconstruct who linked what, and when.

## Sprints as a lifecycle with a side effect

A sprint is a named, goal-bearing container with a four-state lifecycle. The interesting constraint is uniqueness: the partial index permits one active sprint per project, turning "which sprint is running" from a query convention into a storage fact. Closing a sprint is the one lifecycle transition with a blast radius — every non-terminal ticket in it loses its assignment and gains an event, atomically. Done and cancelled tickets retain the assignment as history. The design treats sprint membership as planning state for open work and as provenance for finished work, and the close transaction is where those two meanings part ways.

## Doors, scopes, and the guest wall

Authorization in docket is field-level in the sense that each operation family has its own right: filing is not describing, claiming is not reviewing, planning is not deciding. The granularity lets a badge file and read without being able to commit work, or claim without being able to accept. Three scopes modulate those rights. `all` is the broad grant. `project` narrows to one project key. `channel` never satisfies a project-scoped check, though it passes the unscoped checks used for project creation and the event stream — a combination that deserves scrutiny, because the stream is the one surface where an unscoped acceptance is also the final acceptance.

Above the doors sits the guest wall, which is not a right at all but a property of the badge kind and the project audience. A `Visitor` on an in-house project is refused before any door is consulted, and list-shaped operations filter the wall's victims out of their results. The wall encodes an audience policy in the data model rather than in grants: guest projects are visible to visitors who hold read doors, in-house projects are invisible to visitors regardless of doors. Whether visibility filtering should happen before or after page limits is a visible tension in the implementation — lists are limited by SQL first and filtered afterwards, so a guest-walled or door-less project can consume page slots. The alternative, filtering in SQL, would intertwine authorization with every query shape.

`Owner` and `Chief` collapse the model: every right, every project, no claim bound. Yet two rules remain `Owner`-only — the assignee bypass and review separation. Holding every right is not the same as being exempt from the ethics of the workflow. A chief who submitted work still cannot accept it. That asymmetry is intentional in the code and tests, and it is the clearest statement of what the door model is for: doors answer "may this badge perform this operation," while separation rules answer "may this badge perform this operation on its own work."

## Idempotency and boundedness

Retries are inevitable over HTTP, and ticket creation is exactly the operation where a retry must not double-file. The receipt mechanism keys a write by operation, actor, and payload hash under a caller-supplied command id. Identical replays return the stored response; a reused id with a different payload is a conflict, because the caller is either confused or malicious, and both deserve a loud failure. The receipt is written before the output-size check, which means an oversized success is recorded and replayed as the same size error rather than re-executed. That ordering favors at-most-once execution over first-response success — a defensible choice for writes, and a surprising one for readers who expected truncation.

Boundedness is a protocol stance throughout. Bodies are capped before parsing, output is capped after serialization, pages are capped before querying, and text fields are capped before storage. The 32 KiB output cap in particular converts "large result" from a performance problem into a protocol error (`payload_too_large`), forcing callers to page. The tradeoff is real: a legitimate 200-row list can fail where a 25-row list succeeds, and the caller learns the bound only by hitting it. The alternative — truncation with a cursor — would require list operations to expose continuation state that the current offset-based paging does not.

## Invariants worth protecting

The invariants below are enforced by a combination of schema constraints, transaction boundaries, and pure state-machine functions. The state machine is the centerpiece: its transition table and transition function are tested bidirectionally, so the documented edges and the implemented edges cannot silently diverge. `done` and `cancelled` are terminal in that table, and every applicator either preserves the table or returns a conflict.

| Invariant | Mechanism |
| --- | --- |
| Project key and slug are unique | Pre-checks plus table `UNIQUE` constraints |
| One active sprint per project | Unique partial index on `life = 'active'` |
| One parent per ticket | Unique partial index on `relations.kind = 'parent'` |
| Ticket sequences are monotonic per project | `next_seq` incremented inside the filing transaction |
| Dependency and parent graphs are acyclic | DFS cycle checks before insert |
| `blocked.waiting >= 1` | Constructors set positive counts; resolution transitions at 1 |
| Claim epochs never decrease | `last_epoch` preserved; takeover increments |
| A revocation frees only earlier claims | `event.seq > claim.badge_stream_seq` guard |
| Terminal tickets do not mutate | `ensure_mutable` plus terminal states with no outgoing edges |
| Command ids are single-purpose | Receipt hash comparison in dispatch |
| A cancelled ticket has no open dependents | Dependent count checked in the cancel transaction |
| An archived project holds no live work | Claimed/review tickets block archive |

Schema is the second line of defense. `STRICT` tables, check constraints on priorities and kinds, foreign keys with the right cascade behavior, and generated columns for state-derived query fields keep SQLite honest even if a caller bypasses the pure functions. The generated columns are the interesting compromise: state remains a JSON document for flexibility, while `state_kind`, `claim_holder`, and `claim_until` become indexable facts for the queries that matter (queues, needs, archive guards, sweeps).

## What the design leaves open

Several seams are visible and documented as open questions in the knowledge map. The event stream's unscoped read acceptance is the sharpest: a correctly scoped deployment would likely filter events per project and apply the guest wall, as list operations do. Expiry has no scheduler, so lapsed claims wait for a takeover to become visible as available work. Relation changes and administrative lifecycle transitions leave no events, so the audit log answers "what happened to this ticket" better than "what happened in this project." And observability is intentionally thin — a debug log line for poll failures, a health endpoint, and the event table — which suits a single-binary work tracker but would need supplementation in a larger deployment.

None of those seams undermine the core invariants. They mark the boundary between what docket guarantees — authenticated, door-checked, fenced, transactional ticket work — and what its operators must still decide around it.
