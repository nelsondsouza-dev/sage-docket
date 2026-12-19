# How to manage tickets and queues

Use this guide to run tickets from filing to completion, or to sequence work across projects and sprints. Every command is `docket op <name> --json '<payload>'`. The CLI sends the request to the docket HTTP server with your session bearer token. Responses are pretty-printed JSON.

Examples assume:

```sh
export SAGE_DOCKET_URL=http://127.0.0.1:4296
export SAGE_DOCKET_SESSION_FILE=/path/to/session-file
```

## 1. Create and inspect projects

Create a project:

```sh
docket op project-create --json '{"key":"AP","slug":"ap","title":"Alpha","audience":"in_house"}'
```

Create a guest-audience project:

```sh
docket op project-create --json '{"key":"PUB","slug":"pub","title":"Public","audience":"guest"}'
```

List and show projects:

```sh
docket op project-list --json '{}'
docket op project-show --json '{"key":"AP"}'
```

Filter by lifecycle:

```sh
docket op project-list --json '{"life":"active"}'
```

Archive a project. The call is refused while any ticket in it is `claimed` or `review`:

```sh
docket op project-archive --json '{"key":"AP"}'
```

## 2. File tickets into backlog, ready, or blocked

File into `backlog` (the default when `commit` is false or omitted):

```sh
docket op ticket-file --json '{"project":"AP","title":"Backlog work"}'
```

File directly into `ready`. This requires the `decide` right in addition to `file`:

```sh
docket op ticket-file --json '{"project":"AP","title":"Ready work","commit":true}'
```

File with details, priority, labels, and an assignee:

```sh
docket op ticket-file --json '{
  "project":"AP",
  "title":"Detailed ready work",
  "description":"What and why",
  "plan":"How",
  "priority":"high",
  "labels":["Backend"," urgent "],
  "commit":true
}'
```

Priority accepts `0`/`none`, `1`/`urgent`, `2`/`high`, `3`/`medium`, `4`/`low`. Labels are trimmed, lowercased, sorted, and de-duplicated; at most 32 are allowed.

File a ticket blocked by an existing ticket. The commit flag must be true for the ticket to land in `blocked` immediately; with `commit:false` it lands in `backlog` despite the blocker:

```sh
docket op ticket-file --json '{"project":"AP","title":"Second step","commit":true,"blockers":["AP-1"]}'
```

If `AP-1` is done or cancelled, it does not count as open and the new ticket lands in `ready`.

## 3. Describe, plan, and decide

Update the descriptive fields:

```sh
docket op ticket-describe --json '{"id":"AP-1","title":"New title","description":"Updated body","labels":["api"]}'
```

Update the execution fields. Pass `null` for `sprint` to clear the sprint:

```sh
docket op ticket-plan --json '{"id":"AP-1","plan":"Ship Tuesday","priority":"urgent"}'
docket op ticket-plan --json '{"id":"AP-1","sprint":"S1"}'
docket op ticket-plan --json '{"id":"AP-1","sprint":null}'
```

Assign or triage. `ticket-decide` changes only the assignee; `null` clears it:

```sh
docket op ticket-decide --json '{"id":"AP-1","assignee":"worker-1"}'
docket op ticket-decide --json '{"id":"AP-1","assignee":null}'
```

Done and cancelled tickets refuse updates.

## 4. Link parents, related tickets, and duplicates

Link a child to its parent:

```sh
docket op ticket-link --json '{"from":"AP-2","to":"AP-1","kind":"parent"}'
```

Link related tickets:

```sh
docket op ticket-link --json '{"from":"AP-3","to":"AP-1","kind":"related"}'
```

Mark a duplicate. Both tickets must be in the same project:

```sh
docket op ticket-link --json '{"from":"AP-3","to":"AP-1","kind":"duplicate_of"}'
```

Each ticket has at most one parent. Linking a second parent, or forming a parent cycle, returns `409 conflict`.

Remove a relation:

```sh
docket op ticket-unlink --json '{"from":"AP-2","to":"AP-1","kind":"parent"}'
```

## 5. Add and resolve dependencies

Add a blocker. The blocked ticket must be `backlog`, `blocked`, or `ready`; attempts that would create a cycle are refused:

```sh
docket op dep-add --json '{"blocker":"AP-1","blocked":"AP-2"}'
```

Effect when `AP-1` is open:

| Blocked state before | After |
| --- | --- |
| `backlog` | unchanged; the open count is applied at promote time |
| `blocked` | `waiting` increases by 1 |
| `ready` | `blocked` with `waiting: 1` |

Resolve dependencies by completing the blocker. When a ticket reaches `done` through review acceptance, every dependent is decremented in the same transaction: `waiting > 1` stays `blocked`; `waiting == 1` becomes `ready`.

Cancel a ticket. Refused while an open dependent exists:

```sh
docket op cancel --json '{"id":"AP-1","reason":"No longer needed"}'
```

## 6. Promote and shelve

Promote a backlog ticket. Open dependencies land it in `blocked`; no open dependencies land it in `ready`. The response includes the primary ticket at the top level plus a `tickets` array. Backlog children linked by `parent` are promoted too, recursively:

```sh
docket op promote --json '{"id":"AP-1"}'
```

Shelve ready or blocked work back to `backlog`:

```sh
docket op shelve --json '{"id":"AP-2"}'
```

## 7. Claim, renew, release, and submit

Claim a ready ticket. Keep the returned `epoch`:

```sh
docket op claim --json '{"id":"AP-1","lease_ms":600000}'
```

The lease must be between `60000` and `86400000` ms. If `lease_ms` is omitted, the server default is `600000`.

Renew your own live claim with the epoch you received:

```sh
docket op renew --json '{"id":"AP-1","epoch":1,"lease_ms":600000}'
```

Record a progress note or attach a build while claimed:

```sh
docket op ticket-status --json '{"id":"AP-1","note":"Halfway through the migration"}'
docket op build-link --json '{"id":"AP-1","build_id":"build-42"}'
```

Release back to `ready`:

```sh
docket op release --json '{"id":"AP-1","epoch":1}'
```

Submit for review, optionally recording a build:

```sh
docket op submit --json '{"id":"AP-1","epoch":1,"build_id":"build-42"}'
```

A stale epoch returns `409 conflict`. Reclaiming after a release or after the lease lapses returns a higher epoch.

## 8. Review: accept or send back

Accept. The submitter cannot accept their own submission unless they are `Owner`. Acceptance resolves dependents in the same transaction:

```sh
docket op accept --json '{"id":"AP-1"}'
```

Send back to `ready` with a reason:

```sh
docket op send-back --json '{"id":"AP-1","reason":"Missing migration test"}'
```

## 9. Read work queues

List ready work in `queue` order: priority first (`urgent`, `high`, `medium`, `low`, then `none`), then sequence:

```sh
docket op queue --json '{"project":"AP"}'
docket op queue --json '{"project":"AP","assignee":"worker-1","limit":20}'
```

With `assignee`, unassigned tickets are included alongside tickets assigned to that badge.

See what needs your attention: your open claims and reviews submitted by other people:

```sh
docket op needs --json '{"limit":50}'
```

List and filter tickets:

```sh
docket op ticket-list --json '{"project":"AP","state":"ready","limit":50,"offset":0}'
docket op ticket-list --json '{"project":"AP","label":"backend"}'
docket op ticket-list --json '{"holder":"worker-1"}'
```

Show one ticket and its history:

```sh
docket op ticket-show --json '{"id":"AP-1"}'
docket op ticket-history --json '{"id":"AP-1","limit":50}'
```

Search titles, descriptions, plans, and labels. Multiple words require every word to match:

```sh
docket op search --json '{"query":"migration test"}'
docket op search --json '{"query":"migration","project":"AP"}'
```

## 10. Retry safely with command ids

Pass `--command-id` on writes you may retry. Replaying the same id with the same payload returns the stored response without doing the work twice; reusing the id with a different payload is a conflict:

```sh
docket op ticket-file --command-id file-ap-42 --json '{"project":"AP","title":"Retry me","commit":false}'
```

The CLI sends it as the `Idempotency-Key` header. The server also accepts a top-level `command_id` field in the JSON payload, but the header takes precedence.

## 11. Manage sprints

Plan and start a sprint. One active sprint per project is enforced:

```sh
docket op sprint-plan --json '{"project":"AP","name":"S1","goal":"Ship the migration"}'
docket op sprint-start --json '{"project":"AP","name":"S1"}'
```

Assign tickets by sprint name or sprint id. With `ticket-file`, the sprint must be `planned` or `active`:

```sh
docket op ticket-file --json '{"project":"AP","title":"Sprint work","commit":true,"sprint":"S1"}'
docket op ticket-plan --json '{"id":"AP-3","sprint":"S1"}'
```

Close the active sprint. Open tickets lose their sprint assignment and gain a `ticket.sprint_closed` event; done and cancelled tickets keep theirs:

```sh
docket op sprint-close --json '{"project":"AP","name":"S1"}'
```

Drop an empty planned sprint:

```sh
docket op sprint-plan --json '{"project":"AP","name":"S2","goal":"Later"}'
docket op sprint-drop --json '{"project":"AP","name":"S2"}'
```

List and show sprints:

```sh
docket op sprint-list --json '{"project":"AP"}'
docket op sprint-show --json '{"project":"AP","name":"S1"}'
```

## 12. Paginate large reads

Pages default to 50 and cap at 200. Because responses are capped at 32 KiB, use smaller limits and `offset`:

```sh
docket op ticket-list --json '{"project":"AP","limit":25,"offset":25}'
```

If you receive `payload_too_large`, reduce `limit`.

## Common failures

| Symptom | Cause | Action |
| --- | --- | --- |
| `door_closed` | The badge lacks the required right on that project | Request the grant from the badge office; see [How to enforce badge doors](how-to-enforce-badge-doors.md) |
| `guest_wall` | A `Visitor` badge touched a non-guest project | Use a non-visitor badge, or a `guest` project |
| `conflict` with stale epoch | The claim was released, taken over, or renewed by someone else | Re-read the ticket, then retry with the current epoch |
| `conflict` on dependency cycle | The edge would close a cycle | Remove an existing edge or reorder the work |
| `payload_too_large` | The response exceeded 32 KiB | Lower `limit` or page with `offset` |
| `validation_error` on lease | `lease_ms` outside 60000..=86400000 | Correct the value and retry |
