# How do I continue a Myrlet task across rounds?

Submit a Myrlet Task with `--completion-policy manual` and wait for it to become `idle`. Use `myrlet append` with the same Task ID and a new instruction to start the next Round in the same native Session, then run `myrlet close` when the work is complete.

Manage Tasks with an `owner` API credential, an `owner`-tier Worker or Admin. For global observation only, use `readonly`. See [Owner Agent guide](agent-integration.md#authenticate).

Myrlet is CLI-first: these commands are usually run by your own coding Harness acting as the Owner Agent, while the Web UI’s Task workspace is read-only. The normative Task and Round model is owned by the [Task model](../architecture/task-model.md); exact CLI syntax by the [CLI reference](../../skills/myrlet/references/cli.md).

**Task is the unit of work; Round is the unit of interaction; Idle separates Rounds.** A Task keeps its ID, ownership, dependencies, claim, Slot, and live native execution across Rounds. A Round is one contiguous interval of actual work, numbered from 1. Two successive Rounds are separated by a real Worker-observed Idle boundary; running Steers without an intervening Idle stay in the same Round. A rejected input creates no Round.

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

The trigger validates the definition and applies the ordinary readiness rule: `queued` when every dependency condition is satisfied, otherwise `held`. The Task ID does not change. A Worker claim commits `starting`; actual execution opens Round 1 and moves the Task to `running`. An incomplete draft returns `400 InvalidInput` and remains a draft. A draft is never claimed, woken, or counted in the queued backlog; an eligible idle Worker cannot release it.

Drafts release only through an explicit `trigger`. No successor Draft is created; automatic release uses standalone Schedules (`create schedule`, `update schedule:<id>`, `delete schedule:<id>`).

## Schedule work with standalone Schedules

Schedules are standalone records, not Drafts or Tasks. Global readers can list and inspect them; `owner` or `admin` can create, edit, pause, resume and delete them; Task owner assignment is not an authorization boundary. A due Schedule transactionally creates a normal Task from its Task Definition template (with no Task owner assignment) and records the occurrence identity so restart or duplicate scans cannot create a second Task for one occurrence. A repeating Schedule advances to the first whole interval after the firing time; a one-shot Schedule clears its trigger after firing. The Web UI only monitors standalone Schedules read-only; create, edit, pause/resume, and delete them through the CLI or an Owner Agent.

A Schedule’s Task Definition template cannot set `role` or `handle`: both apply only to Task submission, and the Hub rejects either with `400 InvalidInput`.

```bash
# Start five minutes from now, then repeat every 24 hours.
at_ms=$(( ($(date +%s) + 300) * 1000 ))
myrlet --json create schedule --name 'Dependency audit' --file task.json \
  --next-trigger-at-ms "$at_ms" --repeat-every-seconds 86400 \
  --idempotency-key audit-schedule-1
myrlet --json list schedules
myrlet --json show 'schedule:<schedule-id>'
myrlet --json update 'schedule:<schedule-id>' --schedule-enabled false   # pause
myrlet --json update 'schedule:<schedule-id>' --schedule-enabled true    # resume
myrlet --json update 'schedule:<schedule-id>' --next-trigger-at-ms '<new-unix-ms>'
myrlet --json delete 'schedule:<schedule-id>'
```

Retiming to an already-recorded occurrence instant is rejected as invalid input. An invalid template fails the firing transaction and creates no Task. Task definitions no longer carry `triggerAtMs`, `repeatEverySeconds`, or `repeat`.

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

The Task becomes `queued` when every declared dependency condition is satisfied, or `held` otherwise. A `held` Task reports the blocking IDs, statuses, and conditions in `blockedBy`. A `finished` dependency waits for the prerequisite to finish; an `idle` dependency is satisfied by a durable Round settled with reason `idle` or by Finish. The readiness table is owned by [Submission and readiness](../architecture/task-model.md#submission-and-readiness).

Common submission options:

| Need | Option |
| --- | --- |
| A child Task | `--parent-task-id <id>` (maximum 5 levels) |
| Follow-up lineage | `--source-task-id <id>` (immutable link to an earlier Task) |
| A sibling dependency, satisfied when finished | `--depends-on <id>` (repeatable) |
| A sibling dependency, satisfied by a durable idle Round or Finish | `--depends-on-idle <id>` (repeatable) |
| A logical grouping | `--space <id>` (default `general`) |
| Required environment | `--capability <name>` (from the Hub capability list) |
| Structured context | `--input <json>`, `--expected-output <json>`, `--ref <text>` |
| Soft routing | `--preferred-executor-kind claude\|codex\|pi\|acp\|process`, `--preferred-executor-name <name>` |
| Harness model | `--preferred-model <model>` (omit for the Harness default) |
| Completion policy | `--completion-policy auto\|manual` |
| Claim priority | `--priority high\|normal\|low` (default `normal`) |
| A full definition file | `--file task.json` |

`--preferred-model` is passed unchanged to the Harness that runs the Task. Worker inventory advertises the operator-maintained model lists per Executor, but the list is advisory: an explicit value that is not advertised is still accepted, and no validation against the advertised list occurs. When a Worker configures several named `acp` instances, `--preferred-executor-name` selects one by its exact alias, or an exact advertised model match prefers that instance; otherwise declaration order applies. Inspect a Worker with `myrlet show worker:<worker-id>` (add `--json` for the same inventory as structured data).

Use a unique `--idempotency-key` for each new submission. Retry a lost response with the same key and body. Keys are scoped by operation and effective caller: each CLI/API credential uses its own `credential_id`, all browser sessions share one Web-login scope, each OAuth subject uses its stable subject principal, and each Worker uses its Worker ID. `submit` prints a receipt (`id`, `status`, `ownerWorkerId`); `trigger` returns `taskId` and `status`. Use `show` for current state.

Wakeup scans and claim candidates visit ready `high`, then `normal`, then `low` Tasks, and keep FIFO arrival order within one priority. A claim still commits only for one named Task: priority never preempts, and multiple Workers or explicit claims can race so a lower-priority Task is not guaranteed to remain unclaimed. Priority never overrides dependency readiness: a `held` Task stays unclaimable regardless of priority. There is no priority aging or starvation guarantee. `list tasks` and `show` display the priority; see [Task Priority](../architecture/task-model.md#task-priority).

## Continue work across Rounds

**Goal:** keep one Task and one claim while an Owner and a Worker iterate.

When a manual Task settles, it becomes `idle` with its claim and live native execution intact. A further authorized `append` starts a new Round in the same native Session; no new Task is created for each review pass. Use `sourceTaskId` only when you deliberately want a separate Task with fresh native execution and independent scheduling.

- Read the settled Round before sending more input: `myrlet --json show '<task-id>' --round '<number>'`; read Activity with `myrlet --json activity '<task-id>'` and filter client-side by each item's `roundNumber`.
- Put durable handoff facts — file paths, branch and commit coordinates, findings — in the Task Result (`result.md`), not only in the native conversation.
- A rejected input leaves the Task `idle` without opening a Round. The full Task record exposes `lastRejectedRequestId` so an Owner can correlate an idle start without guessing.
- If one Task has taken the wrong direction, `cancel` it and submit a linked follow-up Task rather than trying to erase its history.

Every Task still starts a fresh native Session in its own per-Task directory; Myrlet never restores another Task's Session. Rounds are interactions inside that one live execution, not a session-restoration mechanism.

### Hand off to a separate Task

**Goal:** pass durable findings to a Task with independent scheduling, ownership, or native execution.

```bash
# Inspect findings, Round results, and the Task Result from the earlier Task
myrlet --json show '<earlier-task-id>'
myrlet --json rounds '<earlier-task-id>'
myrlet --json activity '<earlier-task-id>' --limit 200

# Submit a clean follow-up Task linked by sourceTaskId
myrlet --json submit \
  --idempotency-key auth-refactor-apply-1 \
  --source-task-id '<earlier-task-id>' \
  --title 'Implement auth refactor option B' \
  --prompt 'Apply option B from the earlier review on branch feat/auth-refresh (src/auth/token.rs). Run unit tests and attach the patch.'
```

Put reusable project conventions in the Space Prompt, and instruct Harnesses to record concrete file paths, branch/commit coordinates, and conclusions in `result.md` (plus any patches or generated files via `myrlet attach`) so follow-up work can act directly without re-exploring from scratch, even across different Workers or Harness kinds.

## Submit a bundle

**Goal:** submit up to 100 related Tasks as one atomic transaction.

`myrlet import --file <bundle>` accepts a JSON Task Bundle or a YAML template
(`.yaml`/`.yml`). Entries may use a stored
[Role](../architecture/collaboration.md#roles-and-readable-handles) for defaults, set a readable
`handle`, and declare bundle-local dependencies with `dependsOn` (`finished`) or
`dependsOnIdle` (`idle`). Bundle-local `parentTaskId` and dependency values use a `clientRef` or
`@handle` from the same file:

```yaml
tasks:
  - clientRef: build
    handle: build
    title: Build {version}
    prompt: Build and test release {version}.

  - clientRef: verify
    handle: verify
    title: Verify {version}
    prompt: Verify release {{version}}.
    dependsOn: '@build'

  - clientRef: gate
    handle: gate
    title: Release gate
    prompt: Approve release {version}.

  - clientRef: publish
    handle: publish
    role: release
    spaceId: general
    title: Publish {version}
    prompt: Publish the verified build.
    dependsOn: verify
    dependsOnIdle: '@gate'
```

Replace `release` with an existing Role on your Hub, or remove `role` if you do not use Roles.
`clientRef` identifies an entry inside the file; `handle` is the readable Task handle created on
the Hub. Entry fields override Role defaults, so the explicit `spaceId` keeps this example in one
Space even if the Role defaults elsewhere.

Expand variables and inspect the ordered plan without contacting the Hub:

```bash
myrlet import --file release.yaml --var version=1.4.0 --dry-run
```

`--var` is repeatable and replaces `{key}` and `{{key}}` in string values. A missing variable
stops the command before submission. During both `--dry-run` and real import, the CLI orders
bundle-local parents and prerequisites before dependents and rejects unresolved local references,
duplicate resolved dependencies, self-parenting, and parent or dependency cycles. A real import
then sends the Bundle atomically:

```bash
myrlet --json import --file release.yaml \
  --var version=1.4.0 --idempotency-key release-1.4.0-1
```

The transaction applies the same readiness rules. Tasks whose dependency conditions are all
satisfied after the transaction become `queued`; the rest stay `held`. It never picks a Worker or
claims a Task. `--dry-run` checks only what is available locally; it does not resolve Role
defaults or verify Hub Roles, Spaces, or external Task IDs. Exact flags are in the
[CLI reference](../../skills/myrlet/references/cli.md#task-coordination), and Bundle behavior is
owned by [Task Bundle import](../architecture/task-model.md#task-bundle-import).

## Inspect Tasks, Rounds, and blockers

**Goal:** find out what a Task is waiting for, what it has run, and whether it can be controlled now.

```bash
myrlet --json list tasks --status held
myrlet --json list tasks --status idle
myrlet --json list tasks --space general --limit 100
myrlet --json show '<task-id>'
myrlet --json tree '<task-id>'
myrlet --json eligibility '<task-id>'
myrlet --json rounds '<task-id>'
myrlet --json show '<task-id>' --round 2
myrlet --json activity '<task-id>'  # Task-global stream; filter client-side by roundNumber
```

- `show` returns the full Task when you may read it in full: definition, `status`, claim, `blockedBy`, the `rounds` statistics object, connectivity and control facts (`workerOnline`, `controlAvailable`), `claimReleasedAtMs`, the Task Result, Artifact metadata, Links, the run record, and `activityCount`. There is no stored Task-level Progress or Usage; both are derived from Rounds.
- `rounds` lists Round summaries in ascending number order. Each summary carries `taskId`, `number`, `startedAtMs`, `endedAtMs`, `settledReceivedAtMs` once settled, the settlement `reason`, the correlating `requestId` when the Round started from live input, `usage`, optional `toolDurationMs`/`toolCallCount`/`toolErrorCount`, `completedSteps`, `knownSteps`, and `hasResult`. Human `rounds` output also shows tool latency share and error rate when observed. The page is bounded (default 20, maximum 100) and returns `nextAfter` when more Rounds exist. Continue from that value with `--after <number>`. The API routes are `GET /v1/tasks/{id}/rounds?after=&limit=` and `GET /v1/tasks/{id}/rounds/{number}`, owned by [Hub API](../architecture/hub-api.md).
- `show ... --round <number>` returns one Round detail: its summary (`hasResult` says whether a Round Result exists) plus the Round's Progress steps and Round Result text. A Round ends with reason `idle`, `interrupted`, `closed`, `terminated`, `cancelled`, or `timeout`; a Round Result may be absent when no complete output exists, and the Task Result is separate.
- `tree` returns a bounded hierarchy; `eligibility` explains whether a Task is claimable now and what is missing.
- `activity` reads the Task-global Activity timeline projected from the Harness's own stdout, starting at `seq 0`. Items may carry a Round association (`roundNumber`) and a `parentSeq` grouping. Activity is one Task-global ordered stream and is not filtered by Round: the CLI has no `--round` option for it, `GET /v1/tasks/{id}/activity?round=<number>` is rejected with `400 InvalidInput`, and callers filter client-side by each item's `roundNumber`. It is best effort: items can be missing or late and `seq` can have gaps, so it is never evidence of completion. Empty stdout yields no items; the Task prompt is not an Activity item. The complete output is the raw archive below.

`show` reports claim capacity and connectivity separately from lifecycle:

| Field | Meaning |
| --- | --- |
| `rounds.current` | The open Round number, or absent when no Round is open. |
| `rounds.observed` / `rounds.settled` | Rounds known to the Hub / Rounds with a durable settlement. |
| `rounds.settledReceivedAtMs` | Hub receipt time of the latest accepted settlement; absent until one settles. Never the Worker-clock `endedAtMs`. |
| `rounds.completedSteps` / `rounds.knownSteps` | Sums over known Round Progress snapshots; unknown future work is not guessed. |
| `rounds.activeMs` | Sum of settled Round durations. |
| `rounds.usage` | Derived token Usage; `null` means unknown, never zero. |
| `workerOnline` | Current Worker connectivity. Not proof that a native execution is reachable or stopped. |
| `controlAvailable` | The current connection proves a usable live control channel for this Task. Stale samples never make a Task actionable. |
| `claimReleasedAtMs` | When the claim was actually released, normally after a confirmed Finish. A terminal status alone does not release the Slot. |
| `lastRejectedRequestId` | On a full Task read, the last control request the Worker conclusively rejected without opening a Round. |

A `held` Task is not claimable. Fix it by finishing a prerequisite (Finish releases waiting siblings), by letting a manual prerequisite settle a durable `idle` Round (which satisfies `idle` edges), or by editing its dependencies. A `cancelled` prerequisite keeps dependents `held` unless a durable `idle` Round already satisfied the condition.

## Edit an unclaimed Task

**Goal:** change a Task's definition or dependencies before a Worker claims it.

While a Task is `draft`, `held`, or `queued`, you may change its definition or dependencies:

```bash
myrlet --json update '<task-id>' --depends-on '<other-id>'
myrlet --json update '<task-id>' --title 'New title'
myrlet --json update '<task-id>' --priority high
myrlet --json update '<task-id>' --handle review-42
myrlet --json update '<task-id>' --clear-handle
myrlet --json update '<task-id>' --capability gpu --capability docker
myrlet --json update '<task-id>' --clear-capabilities
myrlet --json update '<task-id>' --clear-preferred-worker
```

Omitted fields stay unchanged; the CLI sends only the named fields and the Hub merges them. The submit-time `role` cannot be patched. `parentTaskId`, `sourceTaskId`, and `clientRef` are immutable. The Hub revalidates same-Space sibling rules and rejects cycles when the dependencies change, recomputes `held` ⇄ `queued`, and reissues wakeups. If a claim wins the race, the edit fails with `409 InvalidTransition` and the claimed Task keeps its execution context. See [Edits to an unclaimed Task](../architecture/task-model.md#edits-to-an-unclaimed-task).

Once a Task is `starting`, `running`, `idle`, or `closing` it is claimed; its definition is fixed for that claim. Use control operations, not edits.

## Cancel, Finish, and retry

**Goal:** stop work, or start a linked replacement.

```bash
# Cancel a non-terminal Task
myrlet --json cancel '<task-id>' --reason 'superseded'

# Create a new Task from an existing definition, linked by sourceTaskId
myrlet --json retry '<task-id>'
```

- `cancelled` is terminal for the Task immediately. A later settle or Finish report never overwrites it, and cancellation is not proof that a remote process stopped. Previously accepted ordered lifecycle reports still drain for evidence, but they cannot move the Task out of `cancelled`.
- A live claim is retained until the claiming Worker confirms Finish. `claimReleasedAtMs` is the authoritative release fact; `cancelled` alone does not mean the Slot is free.
- Finish is reported only when the Worker proves the process is gone or that it definitely never launched. A missing heartbeat, a disconnect, or an idle sample is not proof.
- A retry creates a new Task and never cancels or replaces the source. See [Business retry](../architecture/task-model.md#business-retry).

## Message a running or idle Task

**Goal:** guide the work that is already executing, or start the next Round after an idle boundary.

A `claude`, `codex`, `pi`, or `acp` execution on a `running` or `idle` Task accepts live control over the CLI through its claiming Worker. `acp` has no Steer, so a running `append` is `unsupported`; `pause` (`session/cancel`) and idle `append` work. A `process` Executor has no interactive control. The Task workspace shows appended messages in **Activity** but offers no direct Harness controls. An explicit mention in [Space Chat](operations.md#space-chat) can also reach a live Task through `append`.

```bash
# Steer the active turn (or start the next Round from idle)
myrlet --json append '<task-id>' --message 'Skip full e2e benchmarks; run unit tests only.'

# Interrupt the active native turn, preserving the execution and Session;
# resume later with append
myrlet --json pause '<task-id>'

# Only apply if the current or next Round matches a Round you have already read
myrlet --json append '<task-id>' --message 'Address the review findings.' --after-round 2 --wait
```

`append` prints an `outcome`, plus optional `roundNumber`, `startsRound`, and `reason`, and exits `1` unless the outcome is `accepted`:

- While a Round is open, Append uses the Harness-native Steer on Pi, Claude Code, and Codex and stays in the same Round; an ACP Executor returns `unsupported` while a turn is active. A Round is a deliverable checkpoint settled after the native foreground turn completes and no explicitly tracked child agent (for example Claude Code Agent/Subagent work or Codex managed child threads) remains active. Ordinary background shell commands, servers, tests, tail/watch monitors and generic notifications do not keep the same Round open; a settled Round and its Result are final, and a later real foreground turn belongs to a new Round. Acceptance means the Harness accepted the Steer, not that the active turn consumed it: keep consumption separate, and do not treat an ended turn as a successful injection. There is no mode choice, and neither the Worker nor the Hub buffers, replays, or deliberately downgrades a running Steer to a later turn; Claude Code's native `priority: "next"` queue is the explicit exception that may continue in the next native turn of the same Session/Round if the active turn ends first. `accepted` guarantees only native acceptance, never consumption or a new Round; an unsupported Harness version stays explicit. A message that actually starts a new Round from Idle reports `startsRound: true` and the anticipated `roundNumber`; an already open Round reports `startsRound: false`. Wait only for an exact request and Round match; never infer it from a prior idle.
- Accepted idle input leaves the Task `idle` until actual execution begins; opening the next Round moves it directly to `running`. A conclusively rejected idle input leaves the Task `idle` without a new Round and is recorded as the claim's last rejected request ID.
- `--after-round <n>` is a compare-and-act guard enforced inside the serialized Worker driver, not merely a CLI check. If the open Round (running) or last settled Round (idle) does not match, the answer carries reason `roundMismatch` and nothing is applied.
- `--wait` waits for the returned Round to settle. A new Round must also carry the same `requestId`. For an in-flight message the open Round keeps its original start request. A prior Idle cannot satisfy either wait.
- `rejected` means the input was not accepted or retained for execution, but it does not prove nothing reached the Harness: a native Steer may already have been transmitted before rejection (for example `noActiveTurn`). `unsupported` and `unavailable` guarantee nothing was sent natively (for example an unsupported Harness version or an offline Worker); a native Steer refusal is reported as `rejected` (`nativeRejected`). There is no delivery-mode field and no mode choice.
- `uncertain` means delivery or consumption could not be confirmed before timeout or disconnect, and Myrlet never retries automatically. Repeat the command with the same `--request-id` so the Worker returns any recorded answer without applying the message twice. The CLI automatically retries only proven non-delivery (`controlBusy`, `workerOffline`, HTTP 503) for a short bounded window with the same request ID and body.

- **Pause** — `pause <task-id>` sends `interrupt`, stops the active native turn where supported, and settles the Round as `interrupted`. The Task returns to `idle` with its claim, Slot, and Session. There is no durable paused status. Pausing an idle Task succeeds idempotently.
- **Confirm interruption** — The Worker returns `accepted` only after native evidence of interruption and durable settlement. Claude Code also requires a successful interrupt receipt confirming withdrawal of queued input. Older versions without these capabilities return `unsupported`.
- **Resume** — Use `append` to resume work, add a constraint, trim scope, or run another review or fix pass. A rejected or handled append on an interrupted Auto Task leaves it live and `idle` until an explicit Append, Close, Cancel, or termination condition.
- **Cancel and restart** — If a long-running Task has gone in the wrong direction, use `cancel` immediately. Inspect captured Rounds, results, and Activity with `show` and `activity`, then submit a follow-up with `--source-task-id`. A new Harness-backed Task starts a fresh Session. Append never restores another Task's Session.

Pause and Close have independent control contracts. The Round settlement gate does not require either operation to wait for all processes to exit. Vocabulary and rules are owned by [Worker protocol — Live Harness Control](../architecture/worker-protocol.md#live-harness-control) and [Harness integration — Interactive execution](../architecture/harness-integration.md#interactive-execution).

### Manual completion and graceful Close

```bash
# Run a further instruction in the same native Session of an idle manual Task
myrlet --json append '<task-id>' --message 'Address the review comments.'

# Gracefully drain accepted work, then close the live execution
myrlet --json close '<task-id>'
```

- **Manual completion** — A Task created with `execution.completionPolicy: "manual"` (supported by `claude`, `codex`, `pi`, and `acp`; omitted means `auto`) keeps its live Harness and Slot after each settled Round.
- **Resume** — Append a further instruction to run it as the next Round in the same native Session, then leave it `idle` again.
- **Close** — An authorized `myrlet close '<task-id>'` moves the Task to `closing`: the current Round and already accepted Steers or queued continuations finish, new appends are rejected, the open Round settles with reason `closed`, and the Worker performs its normal cleanup and Finish. An accepted prompt that has not started when Close is latched still runs inside `closing`, then settles, rather than being dropped.
- **Automatic completion** — With `auto`, an interrupted Task stays `idle` and retains its Slot. It closes automatically on the next ordinary Round settlement.
- **Cancellation and timeout** — Cancel stays immediate; the configured whole-execution timeout includes idle and drain and is never reset by Append.

No Task creation UI exists. See the [completion policy contract](../architecture/task-model.md#execution-completion-policy).

## Read Round Progress, Round Result, and the Task Result

**Goal:** see what each Round did and what the Task has delivered, without guessing.

A Harness may maintain two optional files in its per-Task directory:

- `rounds/<number>/progress.json` — the Progress snapshot for one Round. Step indices are Round-local. Additional work appends steps to that Round's snapshot; a new Round starts a new snapshot. Late writes from an old Round cannot corrupt a newer one.
- `result.md` — the Task-wide Markdown value. It is one actively maintained value: append or replace it across Rounds. It is not a concatenation of Round Results.

The Worker validates and reconciles both. The Hub stores the latest Progress per Round and the latest Task Result, and Activity as one row per `(taskId, seq)`. Progress never changes Task status, and neither Progress nor Activity is a success/failure verdict. The full models are owned by [Harness integration](../architecture/harness-integration.md) and [Task model](../architecture/task-model.md).

The **Round Result** is the last complete assistant message or output captured at the Round boundary. Settlement does not wait for this separate report: it may be `null` or updated later. Re-read `myrlet show <task-id> --round <number>` after changes. The Task Result stays separate.

Task lists and the Snapshot carry the derived `rounds` statistics (`current`, `observed`, `settled`, `settledReceivedAtMs` once settled, `completedSteps`, `knownSteps`, `activeMs`, `usage`) plus `claimReleasedAtMs`, `workerOnline`, and `controlAvailable`. Read the ordered Round history with `myrlet rounds`; `show --round` carries that Round's Progress steps and Result text. There is no whole-Task estimate or completion percentage, because unknown future work is not authoritative.

## Task Result, Artifacts, and Links

**Goal:** understand the Task's durable outputs and retrieve them.

The Task owns one actively maintained **Result** Markdown plus the **Artifacts** and **Links** registered while it ran. There is no Summary deliverable: the per-Round Result replaces that purpose. Changes to these outputs never alter Task status or a Round's outcome. The model is owned by [Deliverables](../architecture/deliverables.md).

Managed Harnesses register outputs through the Worker socket; Pull Workers can register directly via HTTP; a file becomes an Artifact only after `attach`, and a URL becomes a Link only after `link`. The full reporting workflow, outcomes, and verification rules are covered in [Worker Harness Execution — Register Artifacts and Links](worker-harness-execution.md#register-artifacts-and-links). Artifacts persist with the Task independently of Worker-local log retention.

Read the metadata through `show`; download a confirmed Artifact with `myrlet download <task-id> <artifact-id> --output <path>`, which verifies the confirmed byte count and SHA-256 before publishing and never overwrites an existing file. The underlying route is `GET /v1/tasks/{id}/deliverable/artifacts/{artifactId}` with the same full-Task read authorization as other private Task content. The Hub never fetches, proxies, or caches a Link.

## Download the raw Harness stdout archive

**Goal:** obtain the exact Harness stdout for auditing or debugging.

The Worker keeps the exact uncompressed Harness stdout as a separate per-Task archive, independent of the parsed Activity and the local log. A client with full Task visibility (`readonly`, `owner`, `admin`, the claiming Worker, or a Worker with `read` on the Task's Space) downloads it with `myrlet download <task-id> --archive --output <path>` or from `GET /v1/tasks/{id}/archive`; an absent or unconfirmed archive is `404`. The CLI verifies the response byte count and SHA-256 before publishing and never overwrites an existing file. The Hub keeps a confirmed archive by default; if the operator configures `archiveRetentionDays`, the stored file bytes are pruned after that age, its metadata remains for audit, and download returns `404`. The parse can differ from the raw bytes when the Harness emits unknown or malformed records. Raw output can contain secrets, so it follows the Task's read scope and never appears in summaries, the Snapshot, or related-Task reads. Bounds and upload mechanics are owned by [Harness integration — Raw Task archive](../architecture/harness-integration.md#raw-task-archive).

## Wait for a Round or an actionable Idle

**Goal:** block until the handoff boundary you actually need exists.

```bash
# Wait for any named Task to reach a terminal status
myrlet --json watch '<task-id>' --timeout 600

# Wait until this Task has a current actionable idle execution
myrlet --json watch '<task-id>' --until idle --timeout 600

# Wait until Round 2 is durably settled
myrlet --json watch '<task-id>' --round 2 --timeout 600

# Fleet wait: any visible Task becomes actionable idle
myrlet --json watch --until idle --timeout 600

# List the child Task IDs to wake when any of them settles a new Round.
myrlet --json watch '<child-id-1>' '<child-id-2>' --until settled --timeout 600

# Fleet wait: any visible Task settles a new Round after the wait starts
myrlet --json watch --until settled --timeout 600

# Fleet wait: any visible Task has this exact Round settled
myrlet --json watch --round 2 --timeout 600

# Inbox wait: a new visible Inbox message after the cursor or baseline
myrlet --json watch --until inbox --after '<inboxCursor>' --timeout 600

# Combined wait: a new fleet Round settlement or a new Inbox message
myrlet --json watch --until any --after '<inboxCursor>' --timeout 600

# Attention wait: only high-signal Owner signals (Space Chat @owner/@admin,
# Inbox attention, newly failed Tasks, Worker offline/pending approval)
myrlet --json watch --until attention --space '<space-id>' --timeout 600

# Resume the global stream or a wait after a previously observed eventSeq
myrlet --json watch --after-event '<eventSeq>' --until attention --space '<space-id>' --timeout 600
```

- The default targeted wait is terminal-only: `finished`, `failed`, or `cancelled`. It does not wake on Progress, Activity, or a non-terminal status change.
- `--until idle` waits for the current connection to prove a usable live control channel and report this Task among its live interactive executions. It uses only `liveTaskIds` freshness data, never a stored or heartbeat-inferred execution state. A previous idle sample or a stale connection never satisfies it. The rule is owned by [Worker protocol](../architecture/worker-protocol.md).
- `--round <n>` wakes only after that Round has a durable settlement. It is the right boundary before reading a Round Result and deciding on Review/Fix input.
- Omitting Task IDs with `--until idle`, `--until settled`, or `--round <n>` polls the visible non-archived fleet fresh on every round, so Tasks created or changing after the wait starts are included. `--until settled` uses the first successful fleet read as its settled-Round baseline and wakes only on a newer settlement; `--round <n>` wakes on any visible Task whose Round `n` is durably settled. Candidates are re-read authoritatively before the decision is printed, and SSE loss cannot hide the wake-up. A fleet decision has `remaining: []`.
- `--until inbox` follows `nextCursor` from the newest page back to the `--after` baseline (the first successful read if omitted). A match returns `messages` and an `inboxCursor` for the next wait. If the deadline interrupts scanning, keep the original cursor and deduplicate by message ID. `--until any` also wakes for a new fleet Round settlement and can return `terminal`, `messages`, or both. Global readers receive `inbox.changed`; ordinary Workers cannot read the Inbox. Waits verify state by HTTP and do not start an Agent.
- `--until attention` is a high-signal Owner wait over explicit `@owner`/`@admin` Space Chat mentions (`--space <id>` scopes Space Chat to one Space; omit it to poll every visible Space), new unread or pending-decision Inbox messages, newly `failed` Tasks, approved Worker offline transitions, and new pending Workers. Routine Task transitions and peer chatter never wake it. It returns outcome `attention` with `terminal` (`failed` entries), `messages` with `inboxCursor`, `chatMentions`, and `workers`; already-failed Tasks and already-pending Workers on the first successful read are baseline.
- Every wait rereads authoritative state after reconnecting; SSE events are invalidation hints only. Each event carries a monotonic `eventSeq` and Hub-process `epochId`. The global stream and `--until attention`, `--until settled`, or `--until any` accept `--after-event <seq>` to replay retained events after that cursor (`--json` outputs include `eventSeq` and `epochId`; resume-wait decisions also include them). If the cursor was evicted or the Hub restarted, the Hub emits `resyncRequired`; the CLI prints a fresh Snapshot for the global stream, sets `resyncRequired: true` on a wait decision, and you must reconcile with full reads. A missing or forbidden named target is fatal. A timeout is exit `8` with a decision object, not an error. Exact output and exit rules are in [CLI reference — Watch](../../skills/myrlet/references/cli.md#watch).

## Owner-driven Review/Fix example

**Goal:** run several Review/Fix Rounds across two independent Tasks without creating a Task per pass.

```bash
# One Developer Task and one Reviewer Task, each with its own claim and Slot.
myrlet --json submit --idempotency-key review-dev-1 \
  --title 'Implement the auth fix' --completion-policy manual \
  --prompt 'Implement the fix on branch fix/auth-refresh and run unit tests.'

myrlet --json submit --idempotency-key review-check-1 \
  --title 'Review the auth fix' --completion-policy manual \
  --prompt 'Review the current diff and report findings with file and line references.'

# Wait for the Reviewer's first settled Round, then read its durable output.
myrlet --json watch '<reviewer-id>' --round 1 --timeout 1800
myrlet --json show '<reviewer-id>' --round 1

# Hand the findings to the Developer as the next Round, guarded against drift.
myrlet --json append '<developer-id>' \
  --message 'Address the review findings recorded in result.md.' \
  --after-round 1 --wait --request-id dev-round-2

# Read the Developer's new Round and wait for the next review pass.
myrlet --json watch '<developer-id>' --round 2 --timeout 1800
myrlet --json append '<reviewer-id>' \
  --message 'Re-review the updated diff.' --after-round 1 --wait --request-id rev-round-2

# Repeat the two waits/reads until the findings are resolved, then close both.
myrlet --json close '<developer-id>'
myrlet --json close '<reviewer-id>'
myrlet --json watch '<developer-id>' '<reviewer-id>' --timeout 300
```

GitHub remains authoritative for pull-request and review evidence; pass links as normal Task or Round context. The Hub does not decide the next step, create per-Round Tasks, or add dependency edges between the two Tasks. Each Task keeps its own claim, Slot, and native Session until Close. Verify `claimReleasedAtMs` after both reach `finished` before reusing capacity.

## Interpret status honestly

**Goal:** read the lifecycle without treating it as success or failure.

Use `myrlet show <task-id>` for the current status. The values and their legal transitions are owned by [Task model — Lifecycle](../architecture/task-model.md#lifecycle); this guide does not restate them. In practice:

| Status | Meaning |
| --- | --- |
| `draft` | Captured but not authorized to run. |
| `held` / `queued` | Not yet claimed; waiting on a dependency or an eligible Worker. |
| `starting` | Claimed with no Round open yet. |
| `running` | A Round is open and actual execution is in progress. |
| `idle` | The live execution settled with no open Round; the claim and Slot remain. |
| `closing` | Close accepted; accepted work is draining and no new input is allowed. |
| `finished` | Handling ended after a confirmed Finish. **Not** a success or failure verdict. |
| `failed` | Observed abnormal termination (`terminated`) recorded through the ordered lifecycle path; terminal immediately and not proof that a remote process or side effect stopped. |
| `cancelled` | Terminal immediately; not proof that a remote process stopped or the Slot is free. |

`starting`, `running`, `idle`, and `closing` are the claimed statuses; they are not interchangeable with connectivity.
