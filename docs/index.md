# sage-docket documentation

`sage-docket` tracks projects, tickets, dependencies, relations, sprints, and work queues in SQLite while delegating identity and door enforcement to `sage-badge`.

| Section | Focus | Start here |
| --- | --- | --- |
| Tutorials | Guided, repeatable setup from an empty directory | [Learn sage-docket](tutorials/learn-sage-docket.md) |
| How-to guides | Practical steps for everyday ticket and access tasks | [How-to guides](how-to/index.md) |
| Reference | Exact flags, HTTP routes, payloads, and limits | [CLI and HTTP API reference](reference/cli-and-http-api.md) |
| Explanation | Design rationale, fencing invariants, and boundaries | [Architecture and design](explanation/architecture-and-design.md) |

## Code layout

| Path | Role |
| --- | --- |
| `src/lib.rs` | Library root and public re-exports |
| `src/bin/docket.rs` | `docket` CLI binary |
| `src/ops/mod.rs` | Canonical 34-operation table and dispatcher |
| `src/server.rs` | Axum HTTP server and host allowlist |
| `src/store/` | SQLite WAL persistence and FTS5 index |
| `src/machines.rs` | Pure ticket state-machine transitions |
| `src/doors.rs` | Field-level door evaluation |
| `tests/e2e_docket.rs` | End-to-end suite driven against `badge` |

The concise protocol specification lives in [`SPEC.md`](../SPEC.md).
