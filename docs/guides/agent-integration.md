# Owner Agent Guide

By the end of this guide, an Owner Agent will be able to authenticate, submit a Task, watch it run, send in-flight guidance or cancel, read the Deliverable, and decide whether to follow up or retry. The Owner Agent keeps the user's conversation, planning, and decisions in its own session (for example a local Claude Code, Codex, or Pi session equipped with the [Myrlet Agent Skill](../../skills/myrlet/SKILL.md)), delegates scoped work to remote Workers over `myrlet`, and evaluates the result. The embedded Web UI stays a read-only Task monitor and Admin console. It never selects a Worker for a claim and never waits for the Hub to declare success or failure.

This guide is about the Owner Agent that submits, observes, steers, and coordinates Tasks. It is not the Worker Harness that executes a claimed Task; that execution-side workflow is covered in [Worker Harness Execution](worker-harness-execution.md).

Use an owner-tier Worker credential or an Admin token. If you still need a paired Worker, start with [Getting started](getting-started.md). Exact commands are in the [CLI reference](../../skills/myrlet/references/cli.md); authorization semantics are owned by [Authorization](../architecture/authorization.md#principals-and-permission-tiers); the wire contract by [Hub API](../architecture/hub-api.md).

## Authenticate

```bash
export MYRLET_HUB_URL='https://hub.example.com'
export MYRLET_HOME='/var/lib/myrlet-agent'   # supplies an owner-tier Worker credential
# or, for Admin-level coordination and Worker administration, run `myrlet login`
# once on the operator machine; it stores a revocable per-device credential.
```

A Worker or Owner Agent uses its Worker's credential at `$MYRLET_HOME/worker/credentials.json` and inherits the Hub-assigned `worker` or `owner` tier; there is no separate Agent credential. An Agent that must submit and coordinate Tasks needs the `owner` tier or the Admin token. Never place tokens in command arguments, committed files, Task prompts, or logs.

## Report to the operator

Use the Worker credential for sending. If the CLI selects an Admin credential, use the intended Worker home without an Admin override. A regular Worker must reference its own claimed Task. An Owner can omit `--task-id`. The reference never expands Task access.

```bash
myrlet --json create message --task-id '<task-id>' --message 'Review blocked on missing access.' --idempotency-key '<unique-key>'
myrlet --json append 'message:<id>' --message ' Access was restored.' --idempotency-key '<second-key>'
myrlet --json update 'message:<id>' --message 'Review resumed. No action needed.'
```

Keep the returned message ID. Append adds the exact text, including any leading space or newline you supply. For a lost reply retry the same request with the same key. Fetch current state with `show` because a replay returns the original response.

An operator with Admin credentials can use the shared Inbox after a restart.

```bash
myrlet --json list messages --limit 20
myrlet --json show 'message:<id>'
myrlet update 'message:<id>' --read
myrlet update 'message:<id>' --unread
```

Opening a message leaves its marker alone. Editing or appending makes it unread again. A read marker does not authorize an action. A useful instruction for an unattended Owner is “Send verified outcomes and requests for my input to the Inbox. Keep watching unrelated Tasks. Wait for my explicit decision on the blocked work.”

## Standard loop

### 1. Observe

Read the global `GET /v1/snapshot` (or `myrlet --json list tasks` and `myrlet --json list workers`) to inspect Tasks, trees, blockers, Workers, capabilities, active claims, and claimable Task IDs. The Snapshot is a bounded observation, not a reservation or concurrency authority.

### 2. Submit

Submit one Task or an atomic bundle. Submission **authorizes execution**; there is no separate dispatch step:

```bash
myrlet --json submit \
  --idempotency-key release-notes-review-1 \
  --title 'Review the release notes' \
  --prompt 'Check the release notes against the changes in this checkout.' \
  --preferred-executor-kind codex

myrlet --json show '<task-id>'
```

For a task tree, pass `--parent-task-id` and sibling `--depends-on` references, or import a bundle of up to 100 Tasks with local `clientRef` references. Readiness, `held`/`queued`, and `blockedBy` are owned by [Task model — Submission and readiness](../architecture/task-model.md#submission-and-readiness).

### 3. Diagnose blocked work

A `held` Task names its blocking dependency IDs and statuses in `blockedBy`. To unblock it, wait for the prerequisite to reach `finished`, or edit the Task's `dependencies` to point at other siblings. Cancelling a prerequisite does **not** cascade; dependents stay `held` until edited or cancelled. `myrlet eligibility <task-id>` reports claimability and diagnostics without changing state.

### 4. Watch

Subscribe with `myrlet --json watch`. Refresh the Snapshot and visible Tasks on every connection. SSE hints may be lost. Read current state over HTTP before acting.

### 5. Let Workers claim

A `queued` Task is claimable. The Hub wakes an eligible Worker and exactly one claim wins; you never choose the Worker for a matched claim. Slot choice and `requiredCapabilities` are hard constraints; `preferredWorkerId`, `preferredRole`, and `preferredExecutorKind` are soft preferences and never block a claim. See [Wakeup and claim](../architecture/worker-protocol.md#wakeup-and-claim).

### 6. Steer in flight or cancel to pivot

While a Task is `dispatched` on a Harness Executor:

- **Minor course correction**: send one in-flight message with `myrlet --json append '<task-id>' --message '...'` (queued follow-up by default, or `--steer` where active-turn steering is supported). Repeat an `uncertain` request with the same `--request-id`.
- **Wrong direction or time to rethink**: do not leave remote Slots running or try to park them—run `myrlet --json cancel '<task-id>'`, inspect the already-captured `show` and `activity` output to retain useful discoveries, align on the revised approach locally, and submit a clean Task linked with `--source-task-id '<task-id>'`.

### 7. Evaluate outside the Hub

A `manual` completion Task retains the original Harness and Slot after settlement for further Append messages, with explicit graceful Close when the work is accepted. See [Task completion policy](../architecture/task-model.md#execution-completion-policy).

Read the latest Harness-authored Progress, the Task's one Deliverable (`deliverable` on Task detail: Summary, Result Markdown, Artifact metadata, and Links), the Activity timeline and run record (`myrlet --json activity <task-id>`), and the `finished` status. The run record's optional `endOutcome` reports how the Harness's final native turn ended (`completed`, `failed`, or `interrupted`); absent means unknown and it is never a Task success or quality verdict. The Summary never replaces a Result, and Activity is not a verdict. The Hub never judges success or failure. The models are owned by [Harness integration](../architecture/harness-integration.md) and [Deliverables](../architecture/deliverables.md).

### 8. Follow up or retry

- Submit `{"kind":"coordination","title":"Verify"}` with `myrlet --json submit --file group.json`. A group reflects its children. An execution parent ends through its own Worker report.
- A Worker may manage a Task only if it is the effective owner of that Task or an ancestor. Take ownership with `myrlet take <task-id>`; see [Task ownership](../architecture/authorization.md#task-ownership).
- Every Task starts a fresh native Session in its own per-Task directory. For multi-step continuation, pass concrete findings, file/branch coordinates, and Deliverable references explicitly in a new `submit --source-task-id <task-id>`; to rerun the exact same definition, use `myrlet retry <task-id>`. Copying or retrying never cancels or overwrites the source Task.
- Never assume a disconnected Worker stopped executing.

## Conflict and failure handling

- **`409 Conflict` / `409 InvalidTransition` on an edit**: the Task was claimed while you were editing. The claim keeps the context it committed with. Re-read the Task before deciding again; see [Edits to an unclaimed Task](../architecture/task-model.md#edits-to-an-unclaimed-task).
- **Lost owner**: if the owner Worker was revoked or demoted, its writes are rejected. Take ownership or let the Admin act.
- **Lost response**: repeat the exact request with the **same `Idempotency-Key`**. Never invent a new key because a response timed out.
- **Offline Worker or missing Progress**: absence of Progress is not failure or termination. Inspect the Task's `updatedAtMs` and `activityCount` (`myrlet --json show <task-id>`) or read the Activity timeline (`myrlet --json activity <task-id>`), then decide whether to wait, cancel, or create a separate retry Task.
- **Cancellation**: `cancelled` is terminal and is not proof that a remote process or side effect stopped. It also never becomes `finished` later.

## Minimal operating rules

- One Task carries one goal in `prompt`; reusable instructions belong to the scoped Prompts and are captured at claim, not copied into every Task. Ask execution Harnesses (in the Hub or Space Prompt) to write exact file coordinates, branch/commit references, and conclusions in `result.md` and register patches or files with `myrlet attach` so follow-up Tasks start fast in a fresh Session. See [Scoped Prompts and Context](../architecture/context.md).
- Use `spaceId` to group related Tasks; a Space is logical grouping, not a filesystem or execution sandbox. See [Spaces](../architecture/spaces.md).
- Treat Progress as an observation. Consumers never predict remaining time from step estimates or prior durations.
- Keep decisions about dependency changes, cancellation, and retries in the Agent, not in the Hub.
