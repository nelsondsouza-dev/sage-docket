# sage-docket

`sage-docket` is a local-first work tracker (`docket` binary, `sage_docket` library) for projects, tickets, dependencies, sprints, queues, and append-only ticket history. Every operation authenticates against `sage-badge` before parsing payloads, enforces field-level authorization doors, and stores state in SQLite WAL.

This is one of the tools I built for Sage, my personal assistant. [How Sage works](https://www.nelsondsouza.dev/work/sage).

## Architecture

```mermaid
flowchart LR
    CLI[docket CLI] --> Server[Axum HTTP server]
    MCP[MCP stdio] --> Server
    Server --> Ops[Doors and 34 ops]
    Ops --> DB[(SQLite WAL)]
    Server --> BadgeClient[BadgeClient]
    BadgeClient --> BadgeOffice[sage-badge]
    Poller[Stream poller] --> BadgeClient
    Poller --> DB
```

All three interfaces (`docket op`, `POST /api/docket/v1/ops/{name}`, and `docket mcp`) share one dispatcher (`OP_SPECS`). Claims carry a monotonic fencing `epoch` and a time-bounded `lease_ms`, and accepting a ticket in `review` resolves blocking dependencies inside the same database transaction.

## Install

**Homebrew (macOS Apple Silicon & Linux):**

```sh
brew tap nelsondsouza-dev/tap
brew install sage-docket
```

**Prebuilt binaries:** Download the archive for your platform and verify it with `SHA256SUMS.txt` on the [GitHub Releases](https://github.com/nelsondsouza-dev/sage-docket/releases) page.

**Cargo ([crates.io](https://crates.io/crates/sage-docket)):**

```sh
cargo binstall sage-docket
# or build from crates.io:
cargo install sage-docket
```

## Quick start

Build the `docket` binary, list the 34 operations, start a local server in a clean temporary directory, and query `/health` and `/api/docket/v1/ops`:

```sh
cargo build
./target/debug/docket ops
TMP_DIR=$(mktemp -d)
./target/debug/docket serve --bind 127.0.0.1:4296 --db "$TMP_DIR/docket.db" &
SERVER_PID=$!
until curl -sf http://127.0.0.1:4296/health >/dev/null 2>&1; do sleep 0.1; done
curl -sS http://127.0.0.1:4296/health
curl -sS http://127.0.0.1:4296/api/docket/v1/ops
kill "$SERVER_PID" && wait "$SERVER_PID" 2>/dev/null || true
rm -rf "$TMP_DIR"
```

Authenticated calls require a live `sage-badge` server and session file; [Learn sage-docket](docs/tutorials/learn-sage-docket.md) walks through the full ticket lifecycle against both binaries.

## Docs

- [Documentation home](docs/index.md): overview of all four documentation sections.
- [Tutorials](docs/tutorials/index.md): repeatable hands-on walkthroughs starting from [Learn sage-docket](docs/tutorials/learn-sage-docket.md).
- [How-to guides](docs/how-to/index.md): task recipes for [tickets and queues](docs/how-to/how-to-manage-tickets-and-queues.md) and [badge doors](docs/how-to/how-to-enforce-badge-doors.md).
- [Reference](docs/reference/index.md): authoritative CLI, HTTP, operation, state machine, and storage lookup in [CLI and HTTP API reference](docs/reference/cli-and-http-api.md).
- [Explanation](docs/explanation/index.md): design decisions, fencing semantics, and local-first boundaries in [Architecture and design](docs/explanation/architecture-and-design.md).

## Development and review

Run the local CI script before opening a pull request:

```sh
./scripts/ci.sh
```

GitHub Actions is disabled to avoid cloud CI costs; contributors run `./scripts/ci.sh` locally instead. Pull requests require review from the repository owner listed in [CODEOWNERS](.github/CODEOWNERS) (`@nelsondsouza-dev`).

## License and attribution

Licensed under the [Apache License, Version 2.0](LICENSE) with attribution preserved in [`NOTICE`](NOTICE) (Copyright 2026 Nelson D'Souza, Dsouza Data Labs).
