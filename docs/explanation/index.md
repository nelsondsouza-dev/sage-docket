# Explanation

Explanation pages are discursive. They describe why the system is shaped the way it is, what tradeoffs follow from those choices, and which invariants must hold for the design to remain coherent. They do not give step-by-step instructions; use [How-to guides](../how-to/index.md) for tasks and [Reference](../reference/cli-and-http-api.md) for exact definitions.

## Available explanations

| Page | Question it answers |
| --- | --- |
| [Architecture and invariants](architecture-and-invariants.md) | Why docket delegates identity to the badge office, why one operation table serves three transports, why claims are fenced, and what invariants protect correctness |

## Reading guidance

The explanation assumes the reference facts. Where a design tension exists — for example between a strict output cap and large list reads, or between a snapshot event stream and long-lived subscriptions — the page names the tension rather than resolving it. Resolved behavior lives in the reference.
