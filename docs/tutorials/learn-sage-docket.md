# Learn sage-docket

This tutorial takes you from a clean checkout to a running server and a passing test suite. Follow the steps in order. Every command is run from the repository root unless a step says otherwise.

## What you will learn

1. How to build the `docket` binary.
2. How to read the canonical operation table.
3. How to start the HTTP server with a fresh database.
4. How to check the server's health and capability list.
5. How to run the library and end-to-end tests.
6. How to reset to a clean state and repeat the tutorial.

## Before you start

You need:

- Rust and Cargo (edition 2021).
- The `sage-badge` binary for the end-to-end step. The tests read `SAGE_BADGE_BIN`; when it is unset they look for `badge` on `PATH`.
- A free loopback port. This tutorial uses `4296`.

## Step 1 — Reset the tutorial state

Create a dedicated directory and remove any previous contents:

```sh
export TUTORIAL_DIR=/tmp/sage-docket-tutorial
rm -rf "$TUTORIAL_DIR"
mkdir -p "$TUTORIAL_DIR"
```

Everything this tutorial creates lives under `$TUTORIAL_DIR` or in the Cargo target directory. Re-running Step 1 returns you to the same starting point.

## Step 2 — Build the binary

```sh
cargo build --offline
```

This builds the `sage_docket` library and the `docket` binary. The binary is used by `serve`, `ops`, `op`, and `mcp`.

## Step 3 — Read the operation table

```sh
cargo run --offline --quiet -- ops
```

You will see 34 lines. Each line has an operation name, the right it requires, and a short summary. The first rows begin with `project-create`, `project-list`, `project-show`, and `project-archive`; the last rows include `queue`, `needs`, and `search`.

The same table is the source of truth for HTTP, CLI, and MCP. The right column tells you which door a badge needs.

## Step 4 — Start the server

In a terminal, run:

```sh
cargo run --offline --quiet -- serve \
  --bind 127.0.0.1:4296 \
  --db "$TUTORIAL_DIR/docket.db"
```

The process prints:

```text
docket server listening on http://127.0.0.1:4296
```

It creates `$TUTORIAL_DIR/docket.db` and its parent directory if needed. Leave it running for the next step.

The server does not require a badge until you call an operation or the authenticated stream. Starting it with no badge secret is valid; the badge-stream poller is simply not started.

## Step 5 — Check health and discover operations

In a second terminal, check liveness:

```sh
curl -sS http://127.0.0.1:4296/health
```

Expected response:

```json
{"ok":true,"service":"docket"}
```

Read the HTTP operation catalogue:

```sh
curl -sS http://127.0.0.1:4296/api/docket/v1/ops
```

Expected shape:

```json
{"ops":[{"name":"project-create","right":"administer","summary":"Create a project"}]}
```

The response contains all 34 operations. Neither endpoint requires authentication.

An operation call does require a badge. Without `Authorization: Bearer <secret>` the server returns `401 unauthorized`. That is the expected fail-closed behavior; the authenticated operation path is exercised in Step 7.

## Step 6 — Stop the server

Return to the first terminal and press `Ctrl-C`. The process shuts down the HTTP server and, if one was started, the badge-stream poller.

## Step 7 — Run the test suites

Run the library unit tests:

```sh
CARGO_BUILD_JOBS=1 cargo test --offline --lib -- --test-threads=1
```

This revision has 108 passing library tests. They cover types, doors, the state machine, operations, the CLI, the server, the badge client, MCP, and the stores.

Run the end-to-end suite:

```sh
CARGO_BUILD_JOBS=1 cargo test --offline --test e2e_docket -- --test-threads=1
```

This revision has 5 passing end-to-end tests. The suite starts a real `badge` server and a real docket server on loopback ports. It covers:

- fail-closed behavior when the badge office is unreachable;
- field doors, project scope, guest wall, and `max_live`;
- no self-review and dependency unblocking;
- fencing epochs, promote cascade, dependency cycles, and sprint close;
- live badge-stream revocation and the `ConsumerFreesOnlyEarlierClaims` sequence guard.

To run everything in one pass:

```sh
CARGO_BUILD_JOBS=1 cargo test --offline -- --test-threads=1
```

If the end-to-end suite cannot find the badge binary, set the path explicitly:

```sh
export SAGE_BADGE_BIN=/path/to/sage-badge/target/debug/badge
```

## Step 8 — Drive one end-to-end scenario

The scenario test creates a project, mints a member and a worker through the real badge office, files tickets, and exercises claim limits:

```sh
CARGO_BUILD_JOBS=1 cargo test --offline --test e2e_docket \
  auth_field_doors_project_scope_and_max_live -- --test-threads=1
```

This test prints the badge server's startup JSON and finishes with:

```text
test result: ok. 1 passed; 0 failed
```

It does not use `$TUTORIAL_DIR`; it uses temporary directories and free loopback ports.

## Step 9 — Reset

Stop any server you started, then remove the tutorial state:

```sh
rm -rf "$TUTORIAL_DIR"
unset TUTORIAL_DIR
```

You can now repeat the tutorial from Step 1.

## What you verified

- The binary builds offline.
- The canonical operation table has 34 entries.
- The server starts with a fresh database and exposes `/health` and the operation catalogue.
- Unauthenticated operation calls fail closed with `401`.
- The library and end-to-end suites pass against the real badge office.

## Next steps

- To perform ticket and queue work with a live badge session, read [How to manage tickets and queues](../how-to/how-to-manage-tickets-and-queues.md).
- To configure rights, scopes, claim limits, and revocation, read [How to enforce badge doors](../how-to/how-to-enforce-badge-doors.md).
- For exact command, route, field, and limit definitions, read [CLI and HTTP API reference](../reference/cli-and-http-api.md).
