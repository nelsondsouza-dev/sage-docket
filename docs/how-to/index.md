# How-to guides

Practical recipes for running projects, tickets, queues, and access controls on a live `docket` server appear below. Consult [Reference](../reference/index.md) for exact option definitions and [Explanation](../explanation/index.md) for design rationale.

## Available guides

| Guide | Task |
| --- | --- |
| [How to manage tickets and queues](how-to-manage-tickets-and-queues.md) | Create projects and tickets, assign work, sequence dependencies, promote and shelve, run claims through review, and manage sprints |
| [How to enforce badge doors](how-to-enforce-badge-doors.md) | Supply session files, map rights and scopes, apply claim limits, block guests, and revoke access through the badge stream |

## Prerequisites

- A running `docket serve` instance (see [Learn sage-docket](../tutorials/learn-sage-docket.md)).
- A running `sage-badge` office at `SAGE_BADGE_URL` (default `http://127.0.0.1:4295`).
- A session file containing one trimmed bearer secret:

```sh
export SAGE_DOCKET_URL=http://127.0.0.1:4296
export SAGE_BADGE_URL=http://127.0.0.1:4295
export SAGE_DOCKET_SESSION_FILE=/path/to/session-file
```
