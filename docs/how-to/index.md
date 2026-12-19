# How-to guides

How-to guides are task-oriented. Each guide assumes one goal and works through the commands or configuration needed to achieve it. For exact definitions, use the [Reference](../reference/index.md); for background, use the [Explanation](../explanation/index.md).

## Available guides

| Guide | Task |
| --- | --- |
| [Manage tickets and queues](how-to-manage-tickets-and-queues.md) | Create projects and tickets, assign work, sequence dependencies, promote and shelve, run claims through review, and manage sprints |
| [Enforce badge doors](how-to-enforce-badge-doors.md) | Issue session files, map rights and scopes, apply claim limits, block guests, and revoke access through the badge stream |

## Prerequisites for all guides

- A running `docket serve` process. See [Learn sage-docket](../tutorials/learn-sage-docket.md).
- A running `sage-badge` office at `SAGE_BADGE_URL` (default `http://127.0.0.1:4295`).
- A session file containing the bearer secret for the badge you act as. The examples use:

```sh
export SAGE_DOCKET_URL=http://127.0.0.1:4296
export SAGE_BADGE_URL=http://127.0.0.1:4295
export SAGE_DOCKET_SESSION_FILE=/path/to/session-file
```

The file must contain one non-empty secret after trimming whitespace. It is read by the CLI and MCP processes, never by the server directly.
