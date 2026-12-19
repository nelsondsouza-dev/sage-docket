# Learn sage-docket

Follow this guide to exercise the tracker on your own machine from an empty folder. Make sure `curl` and `python3` (with `cryptography`) are installed alongside the compiled binaries, setting `DOCKET=./target/debug/docket` and `BADGE=/path/to/sage-badge/target/debug/badge` if needed.

## Step 1: Prepare a temporary directory and free ports

Let's create an isolated folder and pick two unused loopback ports. Using `mktemp -d` keeps any existing local databases untouched.

```sh
DOCKET="${DOCKET:-./target/debug/docket}"
BADGE="${BADGE:-badge}"
TUTORIAL_DIR=$(mktemp -d)
read -r BADGE_PORT DOCKET_PORT < <(python3 -c '
import socket
def fp():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p
print(fp(), fp())
')
export SAGE_BADGE_URL="http://127.0.0.1:$BADGE_PORT"
export SAGE_DOCKET_URL="http://127.0.0.1:$DOCKET_PORT"
echo "TUTORIAL_DIR=$TUTORIAL_DIR BADGE_PORT=$BADGE_PORT DOCKET_PORT=$DOCKET_PORT"
```

Two ports print alongside the folder path:

```text
TUTORIAL_DIR=/tmp/tmp.hb01CA84Xm BADGE_PORT=54795 DOCKET_PORT=60649
```

## Step 2: Inspect the operation table

Let's print the built-in operation table. Every CLI call, HTTP endpoint, and MCP tool maps back to this 34-row table.

```sh
"$DOCKET" ops
```

Docket prints each operation name, required right, and summary:

```text
project-create         administer   Create a project
project-list           read         List projects
project-show           read         Show a project
project-archive        administer   Archive an idle project
ticket-file            file         File a new ticket
...
queue                  read         List Ready tickets sorted by priority and seq
needs                  read         List caller's open claims and pending reviews
search                 read         Full-text search tickets via FTS5
```

## Step 3: Initialize and start both servers

Docket enforces **doors** (per-service rights such as `docket:file` or `docket:claim`, optionally scoped to a project) by calling `sage-badge` before parsing request bodies. Let's create a fresh badge store, generate an ephemeral owner Ed25519 keypair, and start both daemons in the background.

```sh
"$BADGE" init --handle owner --name "Owner" --db "$TUTORIAL_DIR/badge.sqlite"

python3 - "$TUTORIAL_DIR" > "$TUTORIAL_DIR/owner_pub.json" << 'PY'
import json, sys
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives import serialization
k = Ed25519PrivateKey.generate()
priv = k.private_bytes(serialization.Encoding.Raw, serialization.PrivateFormat.Raw, serialization.NoEncryption()).hex()
pub = k.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw).hex()
open(sys.argv[1] + "/owner.key", "w").write(priv)
print(json.dumps({"credential_id": "tut-owner", "algorithm": "ed25519", "public_key": pub}))
PY
OWNER_PUB_JSON=$(cat "$TUTORIAL_DIR/owner_pub.json")

"$BADGE" serve --bind "127.0.0.1:$BADGE_PORT" --db "$TUTORIAL_DIR/badge.sqlite" \
  --owner-login owner@example.com --owner-public-key "$OWNER_PUB_JSON" \
  > "$TUTORIAL_DIR/badge.log" 2>&1 &
BADGE_PID=$!

"$DOCKET" --badge-url "$SAGE_BADGE_URL" serve --bind "127.0.0.1:$DOCKET_PORT" \
  --db "$TUTORIAL_DIR/docket.db" > "$TUTORIAL_DIR/docket.log" 2>&1 &
DOCKET_PID=$!

for url in "$SAGE_BADGE_URL/health" "$SAGE_DOCKET_URL/health"; do
  for i in $(seq 1 50); do
    curl -sf "$url" >/dev/null && break
    sleep 0.1
  done
done

curl -sS "$SAGE_DOCKET_URL/health"
```

Check health. The JSON response confirms `docket` is listening:

```json
{"ok":true,"service":"docket"}
```

## Step 4: Issue badges and open session files

Non-owners cannot approve their own submissions, so we need two identities. We will issue a `chief` badge (holding all rights, including `administer` and `review`) and a `member` badge (`devone`, granted `read`, `file`, and `claim` with `max_live: 2` on project `AP`), then open sessions for both and write their bearer credentials to session files.

```sh
python3 - "$TUTORIAL_DIR" "$SAGE_BADGE_URL" << 'PY'
import json, sys, urllib.request
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

tdir, burl = sys.argv[1], sys.argv[2]
priv = bytes.fromhex(open(tdir + "/owner.key").read().strip())
key = Ed25519PrivateKey.from_private_bytes(priv)

def req(path, body=None, headers=None, expect_json=True):
    data = json.dumps(body).encode() if body is not None else None
    r = urllib.request.Request(burl + path, data=data, method="POST" if data is not None else "GET")
    if data is not None:
        r.add_header("Content-Type", "application/json")
    for k, v in (headers or {}).items():
        r.add_header(k, v)
    with urllib.request.urlopen(r) as resp:
        raw = resp.read().decode()
        return resp.headers, (json.loads(raw) if expect_json else raw)

_, ch = req("/web/passkey/challenge")
sig = key.sign(ch["challenge"].encode()).hex()
hdrs, _ = req("/web/login", {"credential_id": "tut-owner", "challenge": ch["challenge"], "signature": sig},
              {"Tailscale-User-Login": "owner@example.com"}, expect_json=False)
cookie = [c.split(";", 1)[0].split("=", 1)[1] for c in hdrs.get_all("Set-Cookie") if "sage_badge_session=" in c][0]
oh = {"Authorization": "Bearer " + cookie, "Tailscale-User-Login": "owner@example.com"}

_, chief = req("/api/badge/v1/ops/badge-issue", {"kind": "chief", "handle": "chieftut", "name": "Chief"}, oh)
_, member = req("/api/badge/v1/ops/badge-issue", {
    "kind": "member", "handle": "devone", "name": "Developer One",
    "audience": "in_house",
    "doors": [
        {"service": "docket", "scope": {"kind": "project", "slug": "AP"}, "right": "read"},
        {"service": "docket", "scope": {"kind": "project", "slug": "AP"}, "right": "file"},
        {"service": "docket", "scope": {"kind": "project", "slug": "AP"}, "right": "claim", "max_live": 2}
    ]
}, oh)
_, launcher = req("/api/badge/v1/ops/launcher-register", {
    "name": "tut-launcher", "allowed_kinds": ["chief", "member"]
}, oh)
lh = {"X-Launcher-Secret": launcher["result"]["credential"]}
_, csess = req("/api/badge/v1/ops/session-open", {"badge_id": chief["result"]["badge"]["id"], "renew_length_ms": 3600000}, lh)
_, wsess = req("/api/badge/v1/ops/session-open", {"badge_id": member["result"]["badge"]["id"], "renew_length_ms": 3600000}, lh)
open(tdir + "/chief.session", "w").write(csess["result"]["credential"])
open(tdir + "/member.session", "w").write(wsess["result"]["credential"])
print("chief_id=" + chief["result"]["badge"]["id"])
print("member_id=" + member["result"]["badge"]["id"])
PY
```

Both badge IDs print on stdout:

```text
chief_id=01a28efb-0dfa-728f-9a9d-0aa40e3002ef
member_id=01a28efb-0dfb-7707-9f68-11d08c085657
```

## Step 5: Create the project before filing tickets

Every ticket belongs to a project. Run `project-create` first so `AP` exists in `active` life before any ticket is filed:

```sh
"$DOCKET" op project-create --session-file "$TUTORIAL_DIR/chief.session" \
  --json '{"key":"AP","slug":"ap","title":"Alpha","audience":"in_house"}'
```

```json
{
  "audience": "in_house",
  "created_at": 1797695147552,
  "key": "AP",
  "life": "active",
  "slug": "ap",
  "title": "Alpha",
  "updated_at": 1797695147552
}
```

## Step 6: File two tickets with a blocking dependency

File `AP-1` into `ready` (`"commit": true`). Notice `"last_epoch": 0` because nobody has claimed it yet:

```sh
"$DOCKET" op ticket-file --session-file "$TUTORIAL_DIR/chief.session" \
  --json '{"project":"AP","title":"Set up schema","commit":true}'
```

```json
{
  "assignee": null,
  "build_id": null,
  "created_at": 1797695147567,
  "created_by": "01a28efb-0dfa-728f-9a9d-0aa40e3002ef",
  "description": "",
  "id": "AP-1",
  "labels": [],
  "plan": "",
  "priority": "None",
  "project": "AP",
  "seq": 1,
  "sprint": null,
  "state": {
    "last_epoch": 0,
    "state": "ready"
  },
  "title": "Set up schema",
  "updated_at": 1797695147567
}
```

File `AP-2` with `"blockers": ["AP-1"]`. Because `AP-1` is still open, `AP-2` lands in `blocked` with `"waiting": 1`. AP-2 waits.

```sh
"$DOCKET" op ticket-file --session-file "$TUTORIAL_DIR/chief.session" \
  --json '{"project":"AP","title":"Add seed data","commit":true,"blockers":["AP-1"]}'
```

```json
{
  "assignee": null,
  "build_id": null,
  "created_at": 1797695147581,
  "created_by": "01a28efb-0dfa-728f-9a9d-0aa40e3002ef",
  "description": "",
  "id": "AP-2",
  "labels": [],
  "plan": "",
  "priority": "None",
  "project": "AP",
  "seq": 2,
  "sprint": null,
  "state": {
    "last_epoch": 0,
    "state": "blocked",
    "waiting": 1
  },
  "title": "Add seed data",
  "updated_at": 1797695147581
}
```

## Step 7: Claim, submit, and accept to unblock the dependent

A **lease** (`lease_ms`, bounded between `60000` and `86400000` ms) sets how long a claim stays valid before `until`. Each claim also assigns a strictly increasing **epoch**, a fencing token that stops an older holder from renewing, releasing, or submitting after ownership changes. Let's claim `AP-1` as `member` for 10 minutes (`600000` ms) and verify `"epoch": 1`:

```sh
"$DOCKET" op claim --session-file "$TUTORIAL_DIR/member.session" \
  --json '{"id":"AP-1","lease_ms":600000}'
```

```json
{
  "assignee": null,
  "build_id": null,
  "created_at": 1797695147567,
  "created_by": "01a28efb-0dfa-728f-9a9d-0aa40e3002ef",
  "description": "",
  "id": "AP-1",
  "labels": [],
  "plan": "",
  "priority": "None",
  "project": "AP",
  "seq": 1,
  "sprint": null,
  "state": {
    "badge_stream_seq": 7,
    "epoch": 1,
    "holder": "01a28efb-0dfb-7707-9f68-11d08c085657",
    "state": "claimed",
    "until": 1797695747599
  },
  "title": "Set up schema",
  "updated_at": 1797695147599
}
```

Submit `AP-1` for review, quoting `"epoch": 1`. It moves to `review`:

```sh
"$DOCKET" op submit --session-file "$TUTORIAL_DIR/member.session" \
  --json '{"id":"AP-1","epoch":1}'
```

```json
{
  "assignee": null,
  "build_id": null,
  "created_at": 1797695147567,
  "created_by": "01a28efb-0dfa-728f-9a9d-0aa40e3002ef",
  "description": "",
  "id": "AP-1",
  "labels": [],
  "plan": "",
  "priority": "None",
  "project": "AP",
  "seq": 1,
  "sprint": null,
  "state": {
    "epoch": 1,
    "state": "review",
    "submitter": "01a28efb-0dfb-7707-9f68-11d08c085657"
  },
  "title": "Set up schema",
  "updated_at": 1797695147614
}
```

Accept `AP-1` now using `chief.session`. `AP-1` is done.

```sh
"$DOCKET" op accept --session-file "$TUTORIAL_DIR/chief.session" \
  --json '{"id":"AP-1"}'
```

```json
{
  "assignee": null,
  "build_id": null,
  "created_at": 1797695147567,
  "created_by": "01a28efb-0dfa-728f-9a9d-0aa40e3002ef",
  "description": "",
  "id": "AP-1",
  "labels": [],
  "plan": "",
  "priority": "None",
  "project": "AP",
  "seq": 1,
  "sprint": null,
  "state": {
    "accepted_by": "01a28efb-0dfa-728f-9a9d-0aa40e3002ef",
    "state": "done"
  },
  "title": "Set up schema",
  "updated_at": 1797695147630
}
```

Read `AP-2`. Accepting `AP-1` decremented `AP-2`'s open blocker count in the same database transaction, so `AP-2` is `ready`. Check the JSON output.

```sh
"$DOCKET" op ticket-show --session-file "$TUTORIAL_DIR/member.session" \
  --json '{"id":"AP-2"}'
```

```json
{
  "assignee": null,
  "build_id": null,
  "created_at": 1797695147581,
  "created_by": "01a28efb-0dfa-728f-9a9d-0aa40e3002ef",
  "description": "",
  "id": "AP-2",
  "labels": [],
  "plan": "",
  "priority": "None",
  "project": "AP",
  "seq": 2,
  "sprint": null,
  "state": {
    "last_epoch": 0,
    "state": "ready"
  },
  "title": "Add seed data",
  "updated_at": 1797695147630
}
```

## Step 8: Clean up

Stop both daemons and delete the temporary folder. You have completed the full `sage-docket` loop from badge initialization through dependency resolution.

```sh
kill "$DOCKET_PID" "$BADGE_PID" 2>/dev/null || true
wait "$DOCKET_PID" "$BADGE_PID" 2>/dev/null || true
rm -rf "$TUTORIAL_DIR"
unset TUTORIAL_DIR BADGE_PORT DOCKET_PORT SAGE_BADGE_URL SAGE_DOCKET_URL
```

## Next steps

- See [How to manage tickets and queues](../how-to/how-to-manage-tickets-and-queues.md) for sprints, backlog promotion, search, and pagination.
- See [How to enforce badge doors](../how-to/how-to-enforce-badge-doors.md) for project scopes, `max_live`, guest walls, and stream revocation.
- See [CLI and HTTP API reference](../reference/cli-and-http-api.md) for exact payloads and error codes.
