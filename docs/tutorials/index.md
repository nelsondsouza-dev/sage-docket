# Tutorials

Tutorials guide you step by step from a clean workspace to working software. Every command is verified against the compiled `docket` and `badge` binaries on loopback addresses.

| Tutorial | Outcome |
| --- | --- |
| [Learn sage-docket](learn-sage-docket.md) | Start `badge` and `docket`, create a project, file dependent tickets, claim and submit work, and accept it to unblock downstream work |

## Prerequisites

- Built `docket` binary (`cargo build` in `sage-docket`, or `target/debug/docket`).
- Built `badge` binary from `sage-badge` on `PATH` or referenced by path.
- `python3` with `cryptography`, plus `curl`.
