# Tutorials

Tutorials are learning-oriented. They take you through a complete, repeatable path from a clean state. They do not survey alternatives or explain design decisions; use [Explanation](../explanation/index.md) for that.

## Available tutorials

| Tutorial | What you will do | Time |
| --- | --- | --- |
| [Learn sage-docket](learn-sage-docket.md) | Build the binary, inspect the operation table, start a server, check its health, and run the unit and end-to-end suites | 15–25 minutes |

## Before you begin

- A Rust toolchain compatible with edition 2021.
- The repository checked out locally.
- A writable temporary directory.
- For the end-to-end suite, the real `badge` binary from the `sage-badge` project, available at `SAGE_BADGE_BIN` or at the default path used by the tests.

The tutorial uses only local loopback addresses. It does not require a production badge office.
