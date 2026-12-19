# sage-docket documentation

`sage-docket` is a work-tracker service for projects, tickets, queues, sprints, and field-level doors. The binary is `docket`; the library is `sage_docket`. The service authenticates every operation against `sage-badge` and records ticket history in SQLite.

This documentation follows the four Diátaxis modes. Choose the mode that matches what you need.

| Mode | Use it when you want to… | Start here |
| --- | --- | --- |
| Tutorials | Learn by doing, from a clean state | [Tutorials](tutorials/index.md) |
| How-to guides | Accomplish a specific task | [How-to guides](how-to/index.md) |
| Reference | Look up exact names, fields, routes, and limits | [Reference](reference/index.md) |
| Explanation | Understand the design and tradeoffs | [Explanation](explanation/index.md) |

## Knowledge map

| Document | Contents |
| --- | --- |
| [End-to-end summary](knowledge-map/sage-docket-summary.md) | Scope, repository map, runtime and request diagrams, behavior, contracts, operations, audit findings, open questions |
| [Knowledge map](knowledge-map/sage-docket-knowledge-map.md) | Factual, procedural, and conceptual views, a concept diagram, and question tables |

## Repository

| Path | What it is |
| --- | --- |
| `src/lib.rs` | Library root and public re-exports |
| `src/bin/docket.rs` | `docket` binary |
| `src/ops/mod.rs` | Canonical 34-operation table and dispatcher |
| `src/server.rs` | Axum HTTP server |
| `src/store/` | SQLite persistence |
| `src/machines.rs` | Ticket state machine |
| `src/doors.rs` | Field-level door checks |
| `tests/e2e_docket.rs` | End-to-end tests against a real badge office |

The architecture decision is ADR-0053; the badge dependency is ADR-0054. The behavioral contract is in [`SPEC.md`](../SPEC.md).
