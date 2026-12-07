# Task Workflow

This guide covers the practical Task lifecycle: submit, inspect, diagnose blockers, edit unclaimed work, cancel, finish a coordination-only parent, retry, and read Progress, Result, and Activity. The normative Task model is owned by [Task model](../architecture/task-model.md); exact CLI syntax by the [CLI reference](../../skills/myrlet/references/cli.md).

You need an owner-tier Worker credential or an Admin token for Task coordination. See [Owner Agent integration](agent-integration.md#authenticate).

## Submit a Task

Submission authorizes execution. There is no separate dispatch command.

```bash
myrlet --json tasks submit \
  --idempotency-key auth-refactor-review-1 \
  --title 'Review the auth refactor' \
  --prompt 'Review the diff between main and the auth-refactor branch. Report risks and missing tests.'

# Track it
myrlet --json tasks show '<task-id>'
```

The Task becomes `queued` when every declared dependency is already `finished`, or `held` otherwise. A `held` Task reports the blocking IDs and statuses in `blockedBy`. The readiness table is owned by [Submission and readiness](../architecture/task-model.md#submission-and-readiness).

Common submission options:

| Need | Option |
| --- | --- |
| A child Task | `--parent-task-id <id>` (maximum 5 levels) |
| A sibling dependency | `--depends-on <id>` (repeatable) |
| A logical grouping | `--workspace <id>` (default `general`) |
| Required environment | `--capability <name>` (from the Hub capability list) |
| Structured context | `--input <json>`, `--expected-output <json>`, `--ref <text>` |
| Soft routing | `--preferred-executor-kind claude\|codex\|pi\|process` |
| Harness model | `--preferred-model <model>` (omit for the Harness default) |
| A full definition file | `--file task.json` |

`--preferred-model` is passed unchanged to the Harness that runs the Task. Worker inventory advertises the operator-maintained model lists per Executor, but the list is advisory: an explicit value that is not advertised is still accepted, and no fallback or validation occurs. Inspect a Worker with `myrlet workers show <worker-id>` (add `--json` for the same inventory as structured data).

Use a fresh idempotency key for a new request. Repeating the exact request with the same key replays the committed result; a different caller reusing that key performs its own operation.

## Submit a bundle

A bundle submits up to 100 Tasks atomically, resolving bundle-local `clientRef` parent and sibling references:

```bash
myrlet --json tasks import --file bundle.json --idempotency-key release-42-bundle-1
```

The transaction applies the same readiness rules. Tasks whose prerequisites are all `finished` after the transaction become `queued`; the rest stay `held`. It never picks a Worker or claims a Task. Bundle details are owned by [Task Bundle import](../architecture/task-model.md#task-bundle-import).

## Inspect Tasks and blockers

```bash
myrlet --json tasks list --status held
myrlet --json tasks list --workspace general --limit 100
myrlet --json tasks show '<task-id>'
myrlet --json tasks tree '<task-id>'
myrlet --json tasks eligibility '<task-id>'
myrlet --json tasks activity '<task-id>' --limit 200
```

- `tasks show` returns the full Task when you may read it in full, including status, claim, `blockedBy`, latest Progress steps, the one `deliverable` object (Summary, Result Markdown, Artifact metadata, and Links), the run record, and `activityCount`.
- `tasks tree` returns a bounded hierarchy; `tasks eligibility` explains whether a Task is claimable now and what is missing.
- `tasks activity` reads the ordered Activity timeline projected from the Harness's own stdout: assistant messages, reasoning, commands, file reads and changes, tool calls, and lifecycle or error records, starting at `seq 0`. Empty stdout yields no items; the Task prompt is not an Activity item.

A `held` Task is not claimable. Fix it by finishing a prerequisite (`finished` releases waiting siblings) or by editing its dependencies. A `cancelled` prerequisite keeps dependents `held`.

## Edit an unclaimed Task

While a Task is `held` or `queued`, you may change its definition or dependencies:

```bash
myrlet --json tasks update '<task-id>' --depends-on '<other-id>'
myrlet --json tasks update '<task-id>' --title 'New title'
myrlet --json tasks update '<task-id>' --capability gpu --capability docker
myrlet --json tasks update '<task-id>' --clear-capabilities
myrlet --json tasks update '<task-id>' --preferred-role builder
myrlet --json tasks update '<task-id>' --clear-preferred-worker
```

Omitted fields stay unchanged. `parentTaskId`, `sourceTaskId`, and `clientRef` are immutable. The Hub revalidates sibling rules, rejects cycles, recomputes `held` ⇄ `queued`, and reissues wakeups. If a claim wins the race, the edit fails with `409 InvalidTransition` and the claimed Task keeps its execution context. See [Edits to an unclaimed Task](../architecture/task-model.md#edits-to-an-unclaimed-task).

## Cancel, finish, and retry

```bash
# Cancel any non-terminal Task
myrlet --json tasks cancel '<task-id>' --reason 'superseded'

# Close a coordination-only parent that was never claimed
myrlet --json tasks finish '<task-id>'

# Create a new Task from an existing definition, linked by sourceTaskId
myrlet --json tasks retry '<task-id>'
```

- `cancelled` is terminal. A later Worker finish report never overwrites it, and cancellation is not proof that a remote process stopped.
- A claimed Parent ends through its Worker's finish report. Creating Subtasks never finishes a Parent; a coordination-only Parent is closed explicitly.
- A retry creates a new Task and never cancels or replaces the source. See [Business retry](../architecture/task-model.md#business-retry).

## Read Progress, Result, and Activity

The Harness may write two optional files in its Task directory:

- `progress.json` — one complete plan of execution steps, with status, estimate, and actual times.
- `result.md` — the latest Markdown report.

The Worker validates and reconciles both to the Hub. The Hub keeps the latest Progress and Result per Task, and Activity as one row per `(taskId, seq)`. Progress never changes Task status, and neither Progress nor Activity is a success/failure verdict. The full models are owned by [Harness integration — Progress and Result files](../architecture/harness-integration.md#progress-and-result-files) and [Activity capture](../architecture/harness-integration.md#activity-capture).

Task lists and the Snapshot carry only `progressSummary` (`resolvedSteps`, `totalSteps`, and a floor `percentage`). Full Task detail carries the ordered steps. There is no whole-Task estimate or countdown.

## Deliverables, artifacts, and links

Every Task has exactly one Deliverable with four independently updated parts: the last Assistant **Summary**, the Harness-written **Result**, explicitly registered **Artifacts**, and external **Links**. Deliverable changes never alter Task status or Progress. The model is owned by [Deliverables](../architecture/deliverables.md).

A Harness registers outputs from inside its execution, using the local control socket and no Hub credential:

```bash
# Register a file produced by the Harness (relative to its working directory)
myrlet deliverable artifact add '<task-id>' ./dist/report.pdf

# Register an external resource that already exists elsewhere
myrlet deliverable link add '<task-id>' https://github.com/acme/repo/pull/42 --title 'Pull request'

# Remove one entry; the other parts stay unchanged
myrlet deliverable artifact remove '<task-id>' '<artifact-id>'
myrlet deliverable link remove '<task-id>' '<link-id>'
```

The Worker validates and stages the file, then uploads it in bounded chunks; the Hub verifies its exact length and SHA-256 before the Artifact becomes visible or downloadable. `hubConfirmed: true` means the Hub verified and stored it; a staged file awaiting upload reports pending. `deliverableOutcome` distinguishes `confirmed`, `pending` (retryable, including while disconnected), and `rejected` (the Hub permanently refused it and the local intent was discarded); `hubConfirmed` is true only for `confirmed`. The Worker retains its staged copy until the Hub confirms, so a restart resumes the upload. Artifacts persist with the Task and are independent of raw-log archive expiry. A Harness never receives Hub credentials and never writes Hub storage directly.

Read the metadata through `tasks show`; download a confirmed Artifact from `GET /v1/tasks/{id}/deliverable/artifacts/{artifactId}` with the same full-Task read authorization as other private Task content. The Hub never fetches, proxies, or caches a Link.

## Download the raw Harness stdout archive

The Worker keeps the exact uncompressed Harness stdout as a separate per-Task archive, independent of the parsed Activity and the local log. A client with full Task visibility (Owner, Admin, or the claiming Worker) downloads it from `GET /v1/tasks/{id}/archive`; an absent or unconfirmed archive is `404`. The Hub never expires a confirmed archive, and the parse can differ from the raw bytes when the Harness emits unknown or malformed records. Raw output can contain secrets, so it follows the Task's read scope and never appears in summaries, the Snapshot, or related-Task reads. Bounds and upload mechanics are owned by [Harness integration — Raw Task archive](../architecture/harness-integration.md#raw-task-archive).

## Interpret status honestly

Use `tasks show <task-id>` for the current status. The five values and their legal transitions are owned by [Task model — Lifecycle](../architecture/task-model.md#lifecycle); this guide does not restate them. In practice: `held` and `queued` are not yet running, `dispatched` has a committed claim, `finished` means handling ended and is **not** a success or failure verdict, and `cancelled` is terminal and is not proof that a remote process stopped.
