# How to enforce badge doors

Use this guide to control who may do what in docket. Docket never issues badges and never stores users or passwords. The badge office (`sage-badge`) authenticates the bearer secret and returns the caller identity plus docket doors. Docket then enforces those doors on every operation.

## 1. Understand the check order

For `POST /api/docket/v1/ops/{name}` the server does this, in order:

1. Extract `Authorization: Bearer <secret>`. Missing or empty returns `401 unauthorized`.
2. Optionally read an `X-Badge-Fingerprint` header and forward it to the badge office.
3. Call `POST {badge_url}/api/badge/v1/check` with `{"service":"docket"}`. This happens **before** the body is parsed. If the badge office is unreachable, the call fails closed with `503 badge_unavailable`; a malformed payload cannot mask an outage.
4. Read and parse the JSON body (max 1,048,576 bytes).
5. Dispatch. Handlers enforce the required `docket` right, the guest wall for project-addressed work, and separation rules (`no_self_review`, assignee gate).

`GET /health` and `GET /api/docket/v1/ops` do not authenticate. `GET /api/docket/v1/stream` authenticates and requires an unscoped `read` right.

## 2. Provide a session file

Docket operations need a bearer secret. The CLI and MCP read it from a file that contains a single secret (leading/trailing whitespace is trimmed; an empty file is an error).

Resolution order for `docket op` and `docket mcp`:

1. `--session-file <path>`
2. `SAGE_DOCKET_SESSION_FILE`
3. `SAGE_BADGE_SESSION_FILE`

```sh
export SAGE_DOCKET_SESSION_FILE=/path/to/session-file
docket op ticket-show --json '{"id":"AP-1"}'
```

The server never reads your session file. It receives the bearer token on each request and asks the badge office whether it is live. The MCP stdio server is the exception in shape only: it holds the secret, re-checks the badge office before `tools/list` and `tools/call`, and forwards calls over HTTP.

Fingerprint-bound badges follow the same rule. HTTP callers may send `X-Badge-Fingerprint: <json>`; the server forwards it unchanged to the badge check. The CLI has no fingerprint flag; library callers use `DocketClient::with_fingerprint` and `BadgeClient::with_fingerprint`.

## 3. Map rights to operations

Eight rights exist. The table is the enforced mapping (`OP_SPECS`):

| Right | Operations |
| --- | --- |
| `read` | `project-list`, `project-show`, `ticket-show`, `ticket-list`, `ticket-history`, `sprint-list`, `sprint-show`, `queue`, `needs`, `search` |
| `file` | `ticket-file` (with `commit:true` also requires `decide`) |
| `describe` | `ticket-describe`, `ticket-link`, `ticket-unlink` |
| `decide` | `ticket-decide`, `promote`, `shelve`, `cancel` |
| `plan` | `ticket-plan`, `dep-add` |
| `claim` | `claim`, `renew`, `release`, `submit`, `ticket-status`, `build-link` |
| `review` | `accept`, `send-back` |
| `administer` | `project-create`, `project-archive`, `sprint-plan`, `sprint-start`, `sprint-close`, `sprint-drop` |

Print the table any time:

```sh
docket ops
```

To verify the effective surface for a badge, enumerate without mutating:

- CLI: attempt a read; a `door_closed` body names the missing door, for example `docket:read`.
- MCP: `tools/list` only returns tools whose right the caller holds (unscoped check), and the badge office is re-consulted each time, so revoked doors disappear immediately.

## 4. Scope doors to a project

Doors returned by the badge office have a `right`, a `scope`, and an optional `max_live`. Docket retains only doors whose service is `docket`.

Scopes:

| Scope | `DoorScope` | Effect on a project-scoped check |
| --- | --- | --- |
| `all` | `All` | Matches every project |
| `project` with slug | `Project { slug }` | Matches only when the slug equals the project **key** (for example `AP`), because docket compares the scope slug against `ProjectKey` |
| `channel` with slug | `Channel { slug }` | Never matches a project-scoped check |

Grant the narrowest project scope that covers the work. Example badge-office door shapes that docket's parser accepts:

```json
{ "service": "docket", "right": "plan", "scope": { "kind": "project", "slug": "AP" } }
{ "service": "docket", "right": "claim", "scope": "all", "max_live": 2 }
```

A project-scoped `plan` grant on `AP` opens `ticket-plan` for `AP-1` and refuses `ZZ-1` with `door_closed` naming `docket:plan`. An unscoped check (project creation, stream) accepts any grant with the right regardless of scope; the per-project filters applied afterwards still hide tickets the caller may not read — except for the event stream, which is a global feed gated only by that unscoped check.

`Owner` and `Chief` badges implicitly hold every right on every project, with no scope and no claim limit. Other kinds (`manager`, `member`, `session`, `worker`, `reviewer`, `visitor`) receive no implicit rights.

## 5. Bound live claims with `max_live`

Attach `max_live` only to `claim` doors. Docket takes the largest `max_live` among the caller's claim grants matching the ticket's project. Only grants that carry a numeric `max_live` participate; when no matching grant carries one, the bound is unset (unlimited). `Owner`/`Chief` are never bounded.

The bound counts the badge's live claims (`claim_until > now`) at claim time. Renewing or re-claiming your own live ticket does not consume a second slot. Exceeding the bound returns `409 conflict` (`max_live claims reached`).

```json
{ "service": "docket", "right": "claim", "scope": { "kind": "project", "slug": "AP" }, "max_live": 1 }
```

With the grant above, a worker may hold one live AP claim; a second claim is refused until the first is released, submitted, expired, or revoked.

Separately, an assigned ticket may be claimed only by its assignee, unless the caller is `Owner`. A `Chief` claiming someone else's assigned ticket is refused — the assignee bypass is `Owner`-only even though `Chief` holds every right.

## 6. Apply the guest wall

A project has an immutable audience: `in_house` (default) or `guest`. `Visitor` badges may only touch `guest` projects. Project-addressed operations refuse a visitor on any other project with `403 guest_wall` before the door check; list-shaped operations (`project-list`, `ticket-list`, `needs`, `search`) filter those projects out of their results instead.

All other badge kinds pass the wall for both audiences. Project audience cannot be changed after creation; there is no update operation.

## 7. Separate submitter and reviewer

`accept` and `send-back` refuse the submitter with `403 forbidden` (`no_self_review`) unless the caller is `Owner`. The submitter is the badge recorded on the `review` state at `submit` time. Plan reviews accordingly: the claimer who submits is not the reviewer who accepts.

## 8. Revoke claims through the badge stream

Start the server with a stream secret so it can poll the badge stream continuously:

```sh
docket serve \
  --stream-session-file /path/to/system-session-file
# or: --stream-secret "$SECRET"  (env: SAGE_DOCKET_STREAM_SECRET)
```

With a secret, a background task polls `GET {badge_url}/api/badge/v1/stream` every 250 ms (200 events per poll) as the synthetic badge `system`, applying Finding #6, `ConsumerFreesOnlyEarlierClaims`:

| Badge event | Effect in docket |
| --- | --- |
| `badge.suspended` | Revoke that badge's claims whose recorded `badge_stream_seq` is **strictly below** the event `seq` |
| `badge.retired` | Same |
| `door.revoked` with payload `service == "docket"` and `right` absent or `"claim"` | Same |
| Any other kind | Advances the stored watermark only |

A revoked claim returns to `ready` (`ticket.claim_revoked`). An event whose `seq` is at or before the claim's recorded sequence never frees it.

Without a configured stream secret, revocation still settles opportunistically: before a `claim` operation the server polls once with the caller's token, best-effort. A stream outage does not block the claim, but the recorded watermark may be older. Configure the poller secret for prompt revocation.

## 9. Troubleshoot door failures

| Symptom | Likely cause | Fix |
| --- | --- | --- |
| `401 unauthorized` | Missing/empty bearer, or the badge office rejected the credential | Confirm the session file is non-empty and the session is live in the badge office |
| `503 badge_unavailable` | Badge office unreachable, timed out (10 s total / 5 s connect), or returned a malformed response | Restore the badge office at `SAGE_BADGE_URL`; docket fails closed by design |
| `403 door_closed` with `door: "docket:<right>"` | The badge lacks that right (or its project scope does not match) | Grant the right, scoped to the project key, in the badge office |
| `403 guest_wall` | `Visitor` badge on an `in_house` project | Use a non-visitor badge or a `guest` project |
| `409 conflict` stale epoch | Someone else now holds the claim | Re-read the ticket and retry with the current epoch |
| `409 conflict` max_live | The badge already holds its live-claim allowance | Release or submit an existing claim, or raise `max_live` |
| `403 forbidden` no_self_review | Submitter attempted to accept/send back | Have a different reviewer act, or use an `Owner` badge |

## 10. Run in restricted networks

Docket is designed for loopback and tailnet placement. Requests that present a `Host` outside `localhost`, `127.0.0.1`, `[::1]`, `*.ts.net`, or `100.x.y.z` are refused with `403` before routing, and every response carries restrictive security headers. Badge authentication remains authoritative; host filtering is an additional perimeter check, not a substitute for badge doors.
