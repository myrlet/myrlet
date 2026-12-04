# Owner Agent Integration Guide

Use an Owner-tier Worker credential or an Admin token to submit a Task and read its result. If you still need a paired Worker, start with the [developer quickstart](getting-started.md).

## Submit one Task

```bash
myrlet --json tasks submit --title 'Review the release notes' \
  --prompt 'Check the release notes against the changes in this checkout.' \
  --preferred-executor-kind codex --idempotency-key release-notes-review-1
```

Use the returned `id` with `myrlet --json tasks show <id>`. After a claim, `task.executorKind` identifies the executor that actually received the work. Once handling ends, read `task.resultMarkdown` and the Activity timeline to evaluate the outcome. Use a fresh idempotency key for a new request. For the full command syntax, see the [CLI reference](../../skills/myrlet/references/cli.md).

## Standard loop

1. **Observe**: Read `GET /v1/snapshot` (or `myrlet --json tasks list` / `workers list` / `workers show <id>`) to inspect Tasks, trees, blockers, Workers, capabilities, active claims, and claimable Task IDs. An Owner Agent uses the CLI or the HTTP/SSE API with an `owner`-tier Worker credential; a `worker`-tier credential only reaches its claimed Task and one-hop summaries. The Hub enforces authorization per route, so the Admin token is optional here.
2. **Submit**: Submit one Task (`POST /v1/tasks`) or an atomic Bundle (`POST /v1/task-bundles/import`) with up to 5 hierarchy levels and sibling dependencies. Submission **authorizes execution**; readiness, `held`/`queued`, and `blockedBy` are owned by [Task model — Submission and readiness](../architecture/task-model.md#submission-and-readiness). There is no separate dispatch step.
3. **Diagnose blocked work**: For a `held` Task, read `blockedBy` for the blocking Task IDs and statuses. To unblock it, either wait for the prerequisite to `finish`, or edit the Task's `dependencies` (`POST /v1/tasks/{id}`) to point at other siblings. Cancelling a prerequisite does **not** cascade. See [Task model — Submission and readiness](../architecture/task-model.md#submission-and-readiness).
4. **Watch**: Subscribe to SSE (`GET /v1/events` from Snapshot's `eventCursor`, or `myrlet --json events watch`). Treat SSE frames as invalidation hints and re-read Task detail / Snapshot when making decisions (see [Hub API — Event log and SSE](../architecture/hub-api.md#event-log-and-sse)). `task.result`, `task.activity`, and `task.owner_changed` are hints to refresh, not authoritative payloads.
5. **Let Workers claim**: A `queued` Task is claimable; the Hub wakes an eligible Worker and one claim wins. You never choose the Worker for a matched claim. Slot and capability are hard constraints; `preferredWorkerId`, `preferredRole`, and `preferredExecutorKind` are soft (see [Worker protocol — Wakeup and claim](../architecture/worker-protocol.md#wakeup-and-claim)).
6. **Evaluate outside Hub**: Read the latest Harness-authored Progress, the latest Markdown Result (`resultMarkdown` on Task detail), the Activity timeline and run record (`GET /v1/tasks/{id}/activity`, `run` and `harnessSummary` on the Task), and the `finished` status. A Summary never replaces a Result; activity is not a verdict. Hub never judges success or failure (see [Harness integration](../architecture/harness-integration.md)).
7. **Follow up / retry**:
   - A claimed Parent ends via its Worker's `finished` report; a coordination-only Parent that was never claimed can be closed with `POST /v1/tasks/{id}/finish` (see [Task model — Coordination-only Parents](../architecture/task-model.md#coordination-only-parents)).
   - A Worker may act on a Task only if it is the effective owner of that Task or of an ancestor; take ownership with `POST /v1/tasks/{id}/owner` (see [Authorization — Task ownership](../architecture/authorization.md#task-ownership)).
   - To retry work, create a **new** Task linked by `sourceTaskId` and submit it. Never assume a disconnected Worker stopped executing.

## Conflict and Failure Handling

- **`409 Conflict` / `409 InvalidTransition` on an edit**: the Task was claimed while you were editing; the claim keeps the execution context it committed with. Re-read the Task before deciding again (see [Task model — Edits to an unclaimed Task](../architecture/task-model.md#edits-to-an-unclaimed-task)).
- **Lost owner**: if the owner Worker was revoked or demoted, its writes are rejected. Take ownership or let the Admin act (see [Authorization — Task ownership](../architecture/authorization.md#task-ownership)).
- **Lost response**: Repeat the exact request with the **same `Idempotency-Key`**. Never invent a new key just because a network response timed out.
- **Offline Worker / missing Progress**: Do not treat absence of Progress as failure or termination; inspect last receipt time and decide whether to wait, cancel, or create a separate retry Task.
