# Task Workflow

This guide follows one Task from creation to a recorded outcome. You will create a draft, release it, let a Worker claim it, inspect its Progress and Deliverable, and then decide whether to accept the result, send guidance, or retry. Later sections cover bundles, edits, cancellation, and how to read status.

Myrlet is CLI-first: these commands are usually run by your own coding Harness acting as the Owner Agent, while the Web UI is a read-only Task monitor. The normative Task model is owned by [Task model](../architecture/task-model.md); exact CLI syntax by the [CLI reference](../../skills/myrlet/references/cli.md).

You need an owner-tier Worker credential or an Admin token for Task coordination. See [Owner Agent guide](agent-integration.md#authenticate).

## Create a draft and trigger it manually

**Goal:** save a reusable definition with a stable Task ID without authorizing execution yet, then release that same ID when you are ready. A title is enough to create the draft; fill in the complete definition before triggering it.

```bash
# Capture it
myrlet --json create task --space myrlet --title 'Center the empty canvas'
# returns a TaskReceipt whose status is "draft"

# Fill in the executable definition
myrlet --json update '<task-id>' \
  --prompt 'Center the empty state within the visible canvas' \
  --preferred-executor-kind pi

# Release the existing Task ID when you are ready
myrlet --json trigger '<task-id>' --idempotency-key release-A
```

The trigger validates the definition and applies the ordinary readiness rule: `queued` when every dependency is `finished`, otherwise `held`. The Task ID does not change, and a Worker claim then moves it to `dispatched`. An incomplete draft returns `400 InvalidInput` and remains a draft. A draft is never claimed, woken, or counted in the queued backlog; an eligible idle Worker cannot release it.

Add `--repeat` when creating the draft to opt into a copy-on-trigger chain:

```bash
myrlet --json create task --space myrlet --title 'Nightly dependency audit' --repeat \
  --prompt 'Audit dependencies and open one issue if a fix is available.'
myrlet --json trigger '<task-id>' --idempotency-key audit-2026-12-08
# {"taskId":"ABCDEFGHJKMNPQRS","status":"queued","nextDraftId":"ABCDEFGHJKMNPQRT"}
```

With `--repeat`, triggering releases the current Task ID and, in the same transaction, creates one editable successor draft. The `trigger` response returns that successor's ID as `nextDraftId`; the released Task keeps its original `taskId` and status. The successor is visible and editable immediately and may remain a draft indefinitely; triggering it later releases it and creates the next successor. Finishing or cancelling the released Task never triggers the successor. Repeating the same `trigger` request with the same idempotency key returns the same receipt and `nextDraftId`. Draft creation, triggering, and the exact successor field-copy rules are owned by [Task model — Draft Capture, Trigger, and Repeat](../architecture/task-model.md#draft-capture-trigger-and-repeat).

## Schedule a draft

Use the draft's direct Owner credential. An Admin-created draft starts ownerless. An authorized Owner must first use `myrlet take '<task-id>'` before scheduling it. An ancestor Owner or Admin can still trigger manually or disarm it. Check which credential your CLI will use, since an Admin credential takes precedence.

```bash
# Start five minutes from now, then repeat every 24 hours.
at_ms=$(( ($(date +%s) + 300) * 1000 ))
myrlet --json create task --title 'Dependency audit' --prompt 'Report outdated packages' \
  --repeat --trigger-at-ms "$at_ms" --repeat-every-seconds 86400
myrlet --json list tasks --status draft
myrlet --json show '<task-id>'
myrlet update '<task-id>' --trigger-at-ms '<new-unix-ms>'
myrlet update '<task-id>' --clear-trigger
```

Read `triggerAtMs` on the list entry or in `task.task` on a full read. A single instant needs no `--repeat`. A repeating draft without an interval leaves a manual successor. Triggering early consumes that occurrence. After downtime the Hub releases one overdue occurrence and skips ahead to the first future interval. Runs can overlap because release sets the next time, even if the current execution is still `held`.

To stop a chain, cancel the remaining draft. Clearing its trigger instead keeps it available for manual use. Takeover, demotion, revocation or another principal editing the definition removes its schedule. If the Hub disarms invalid work, inspect the Hub diagnostics, correct the draft and explicitly schedule it again.

## Submit a Task

**Goal:** create one Task and place it in the queue, or hold it on a dependency.

Submission authorizes execution. There is no separate dispatch command.

```bash
myrlet --json submit \
  --idempotency-key auth-refactor-review-1 \
  --title 'Review the auth refactor' \
  --prompt 'Review the diff between main and the auth-refactor branch. Report risks and missing tests.'

# Track it
myrlet --json show '<task-id>'
```

The Task becomes `queued` when every declared dependency is already `finished`, or `held` otherwise. A `held` Task reports the blocking IDs and statuses in `blockedBy`. The readiness table is owned by [Submission and readiness](../architecture/task-model.md#submission-and-readiness).

Common submission options:

| Need | Option |
| --- | --- |
| A child Task | `--parent-task-id <id>` (maximum 5 levels) |
| Follow-up lineage | `--source-task-id <id>` (immutable link to an earlier Task) |
| A sibling dependency | `--depends-on <id>` (repeatable) |
| A logical grouping | `--space <id>` (default `general`) |
| Required environment | `--capability <name>` (from the Hub capability list) |
| Structured context | `--input <json>`, `--expected-output <json>`, `--ref <text>` |
| Soft routing | `--preferred-executor-kind claude\|codex\|pi\|process` |
| Harness model | `--preferred-model <model>` (omit for the Harness default) |
| A full definition file | `--file task.json` |

`--preferred-model` is passed unchanged to the Harness that runs the Task. Worker inventory advertises the operator-maintained model lists per Executor, but the list is advisory: an explicit value that is not advertised is still accepted, and no fallback or validation against the advertised list occurs. Inspect a Worker with `myrlet show worker:<worker-id>` (add `--json` for the same inventory as structured data).

Use a fresh idempotency key for a new request. Repeating the exact request with the same key returns the original receipt; a different caller reusing that key performs its own operation. Task writes print a receipt (`id`, `status`, `ownerWorkerId`), not the Task; read the current state with `show`.

### Continue work from an earlier Task

**Goal:** hand durable findings and files to a new Task without relying on the earlier native Session.

Every claimed Harness-backed Task starts a fresh native Session in its own per-Task directory; Myrlet `0.1.0` does not restore native Sessions across Tasks. Ongoing conversation and multi-day planning live in your Owner Harness, while remote Tasks hand off durable outputs explicitly:

```bash
# Inspect findings, Deliverable metadata, and Activity from the earlier Task
myrlet --json show '<earlier-task-id>'
myrlet --json activity '<earlier-task-id>' --limit 200

# Submit a clean follow-up Task linked by sourceTaskId
myrlet --json submit \
  --idempotency-key auth-refactor-apply-1 \
  --source-task-id '<earlier-task-id>' \
  --title 'Implement auth refactor option B' \
  --prompt 'Apply option B from the earlier review on branch feat/auth-refresh (src/auth/token.rs). Run unit tests and attach the patch.'
```

Put reusable project conventions in the Space Prompt, and instruct Harnesses to record concrete file paths, branch/commit coordinates, and conclusions in `result.md` (plus any patches or generated files via `myrlet attach`) so follow-up Tasks can act directly without re-exploring from scratch, even across different Workers or Harness kinds.

## Submit a bundle

**Goal:** submit up to 100 related Tasks as one atomic transaction.

A bundle submits up to 100 Tasks atomically, resolving bundle-local `clientRef` parent and sibling references:

```bash
myrlet --json import --file bundle.json --idempotency-key release-42-bundle-1
```

The transaction applies the same readiness rules. Tasks whose prerequisites are all `finished` after the transaction become `queued`; the rest stay `held`. It never picks a Worker or claims a Task. Bundle details are owned by [Task Bundle import](../architecture/task-model.md#task-bundle-import).

## Inspect Tasks and blockers

**Goal:** find out what a Task is waiting for and whether it can run now.

```bash
myrlet --json list tasks --status held
myrlet --json list tasks --space general --limit 100
myrlet --json show '<task-id>'
myrlet --json tree '<task-id>'
myrlet --json eligibility '<task-id>'
myrlet --json activity '<task-id>' --limit 200
```

- `show` returns the full Task when you may read it in full, including status, claim, `blockedBy`, latest Progress steps, the one `deliverable` object (Summary, Result Markdown, Artifact metadata, and Links), the run record, and `activityCount`. The run record's optional `endOutcome` reports how the Harness's final native turn ended (`completed`, `failed`, or `interrupted`); absent means no conclusive native ending and is not a success verdict.
- `tree` returns a bounded hierarchy; `eligibility` explains whether a Task is claimable now and what is missing.
- `activity` reads the Activity timeline projected from the Harness's own stdout: assistant messages, reasoning, tool calls under the Harness's native names (including shell commands, file reads, and edits), and lifecycle or error records, starting at `seq 0`. It is best effort: items can be missing or late and `seq` can have gaps, so it is never evidence of completion. Empty stdout yields no items; the Task prompt is not an Activity item. The complete output is the raw archive below.

A `held` Task is not claimable. Fix it by finishing a prerequisite (`finished` releases waiting siblings) or by editing its dependencies. A `cancelled` prerequisite keeps dependents `held`.

## Edit an unclaimed Task

**Goal:** change a Task's definition or dependencies before a Worker claims it.

While a Task is `draft`, `held`, or `queued`, you may change its definition or dependencies:

```bash
myrlet --json update '<task-id>' --depends-on '<other-id>'
myrlet --json update '<task-id>' --title 'New title'
myrlet --json update '<task-id>' --capability gpu --capability docker
myrlet --json update '<task-id>' --clear-capabilities
myrlet --json update '<task-id>' --preferred-role builder
myrlet --json update '<task-id>' --clear-preferred-worker
```

Omitted fields stay unchanged; the CLI sends only the named fields and the Hub merges them. `kind`, `parentTaskId`, `sourceTaskId`, and `clientRef` are immutable. The Hub revalidates sibling rules and rejects cycles when the dependencies change, recomputes `held` ⇄ `queued`, and reissues wakeups. If a claim wins the race, the edit fails with `409 InvalidTransition` and the claimed Task keeps its execution context. See [Edits to an unclaimed Task](../architecture/task-model.md#edits-to-an-unclaimed-task).

## Cancel, finish, and retry

**Goal:** stop work, or start a linked replacement.

```bash
# Cancel any non-terminal Task
myrlet --json cancel '<task-id>' --reason 'superseded'

# Create a new Task from an existing definition, linked by sourceTaskId
myrlet --json retry '<task-id>'
```

- `cancelled` is terminal. A later Worker finish report never overwrites it, and cancellation is not proof that a remote process stopped.
- Submit `{"kind":"coordination","title":"Verify"}` with `myrlet --json submit --file group.json`. A group reflects its children. An execution parent ends through its own Worker report.
- A retry creates a new Task and never cancels or replaces the source. See [Business retry](../architecture/task-model.md#business-retry).

## Message a running Task (or cancel and pivot)

**Goal:** adjust a Task that is already running, or stop it and start a clean follow-up.

A `dispatched` Task running on a `claude`, `codex`, or `pi` Executor accepts one live append over the CLI through its claiming Worker. A `process` Executor does not, and the Web UI exposes no live control surface (appended messages appear passively in the Activity timeline).

```bash
# Queue a follow-up message for the next turn of the active execution
myrlet --json append '<task-id>' --message 'Skip full e2e benchmarks; run unit tests only.'

# Request active-turn steering where the Harness natively supports it (Pi and Codex)
myrlet --json append '<task-id>' --message 'Stop editing integration tests and focus on storage unit tests.' --steer
```

`append` prints an `outcome`, plus optional `delivery` and `reason`, and exits `1` unless the outcome is `accepted`:

- During an active turn only Pi supports native follow-up. For Claude and Codex, wait for a manual execution to become idle. Acceptance does not establish consumption.
- `rejected`, `unsupported`, and `unavailable` mean nothing was sent to the Harness (for example `--steer` on a Harness that does not support active-turn steering, a Task that is already closing, or an offline Worker).
- `uncertain` means delivery could not be confirmed before timeout or disconnect, and Myrlet never retries automatically. Repeat the command with the same `--request-id` so the Worker returns any recorded answer without applying the message twice.

There is no pause or resume: a live execution either continues or is cancelled. Use `append` when the overall direction is sound and you only want to add a constraint or trim scope. When a long-running Task has taken the wrong direction or you need time to rethink, `cancel` it immediately to free the Slot, inspect the already-captured findings with `show` and `activity`, and submit a clean follow-up Task with `--source-task-id`. A new Harness-backed Task always starts a fresh Session; append never restores another Task's Session. Vocabulary and rules are owned by [Worker protocol — Live Harness Control](../architecture/worker-protocol.md#live-harness-control) and [Harness integration — Interactive execution](../architecture/harness-integration.md#interactive-execution).

### Manual completion and graceful Close

```bash
# Run a further instruction in the same native Session of an idle manual Task
myrlet --json append '<task-id>' --message 'Address the review comments.'

# Gracefully drain accepted work, then close the live execution
myrlet --json close '<task-id>'
```

A Task created with `execution.completionPolicy: "manual"` (supported by `claude`, `codex`, and `pi`; omitted means `auto`) keeps its live Harness and Slot after each settled turn. Append a further instruction to run it as the next turn in the same native Session, then leave it idle again. An authorized `myrlet close '<task-id>'` latches a graceful close: the current turn and already accepted follow-ups finish, new appends are rejected, and the Worker performs its normal cleanup and Finish. Cancel stays immediate; the configured whole-execution timeout includes idle and drain and is never reset by Append. No Task creation UI exists. See the [completion policy contract](../architecture/task-model.md#execution-completion-policy).

## Read Progress, Result, and Activity

**Goal:** see what the Task has done and what it produced without guessing.

The Harness may write two optional files in its Task directory:

- `progress.json` — one complete Task-level plan of execution steps, with status, estimate, and actual times. Additional work can append steps without dividing the plan into turns.
- `result.md` — the latest Markdown report.

The Worker validates and reconciles both to the Hub. The Hub keeps the latest Progress and Result per Task, and Activity as one row per `(taskId, seq)`. Progress never changes Task status, and neither Progress nor Activity is a success/failure verdict. The full models are owned by [Harness integration — Progress and Result files](../architecture/harness-integration.md#progress-and-result-files) and [Activity capture](../architecture/harness-integration.md#activity-capture). Harness-facing reporting mechanics are covered in [Worker Harness Execution — Report Progress](worker-harness-execution.md#report-progress).

Task lists and the Snapshot carry only `progressSummary` (`resolvedSteps`, `totalSteps`, and a floor `percentage`). Full Task detail carries the ordered steps. There is no whole-Task estimate or countdown.

## Deliverables, artifacts, and links

**Goal:** understand the four parts of a Task's one Deliverable and retrieve them.

Every Task has exactly one Deliverable with four independently updated parts: the last Assistant **Summary**, the Harness-written **Result**, explicitly registered **Artifacts**, and external **Links**. Deliverable changes never alter Task status or Progress. The model is owned by [Deliverables](../architecture/deliverables.md).

Outputs are registered from inside the execution by the Harness through the local control socket; a file becomes an Artifact only after `attach`, and a URL becomes a Link only after `link`. The full reporting workflow, outcomes, and verification rules are covered in [Worker Harness Execution — Register Artifacts and Links](worker-harness-execution.md#register-artifacts-and-links). Artifacts persist with the Task independently of Worker-local log retention.

Read the metadata through `show`; download a confirmed Artifact with `myrlet download <task-id> <artifact-id> --output <path>`, which verifies the confirmed byte count and SHA-256 before publishing and never overwrites an existing file. The underlying route is `GET /v1/tasks/{id}/deliverable/artifacts/{artifactId}` with the same full-Task read authorization as other private Task content. The Hub never fetches, proxies, or caches a Link.

## Download the raw Harness stdout archive

**Goal:** obtain the exact Harness stdout for auditing or debugging.

The Worker keeps the exact uncompressed Harness stdout as a separate per-Task archive, independent of the parsed Activity and the local log. A client with full Task visibility (Owner, Admin, or the claiming Worker) downloads it from `GET /v1/tasks/{id}/archive`; an absent or unconfirmed archive is `404`. The Hub never expires a confirmed archive, and the parse can differ from the raw bytes when the Harness emits unknown or malformed records. Raw output can contain secrets, so it follows the Task's read scope and never appears in summaries, the Snapshot, or related-Task reads. Bounds and upload mechanics are owned by [Harness integration — Raw Task archive](../architecture/harness-integration.md#raw-task-archive).

## Interpret status honestly

**Goal:** read the six statuses without treating them as success or failure.

Use `myrlet show <task-id>` for the current status. The six values and their legal transitions are owned by [Task model — Lifecycle](../architecture/task-model.md#lifecycle); this guide does not restate them. In practice: `draft` is captured but not authorized to run, `held` and `queued` are not yet running, `dispatched` has a committed claim, `finished` means handling ended and is **not** a success or failure verdict, and `cancelled` is terminal and is not proof that a remote process stopped. A coordination group (`kind: "coordination"`) instead shows `pending`, `active`, or `finished` derived from its children, so read `kind` before `status`.
