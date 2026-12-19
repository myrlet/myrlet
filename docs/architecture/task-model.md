# Task Model

A **Task** is the durable unit of work owned by Hub, and the single identity of a Hub-to-Worker handoff. A Subtask is an ordinary Task with `parentTaskId` set.
A Task is claimed at most once; the claim records the executing Worker and Slot in the Task's `task_claims` association and retains it across Rounds and Idle. `preferredWorkerId` is a soft routing preference and never grants assignment, execution authority, or read visibility.
A `draft` Task captures reusable work without authorizing execution. It has a stable Task ID from creation, is visible and editable like any unclaimed Task, and is released only by an authorized manual trigger. Drafts are never claimed implicitly; automatic release belongs to standalone Schedules, not to a Task or Draft.
Harness Sessions and Harness-managed Workspaces are private to the Harness and are not Task fields or Myrlet identities. A Task's [Space](spaces.md) is a Myrlet logical grouping with at most one optional [Space Prompt](context.md#scoped-prompts), never a Harness Workspace or filesystem workspace.

## Task Tree and Dependencies

- A Task Tree has at most **5 levels** including the Root (`depth` 1..=5).
- A Root has `parentTaskId: null` and `rootTaskId == taskId`. `parentTaskId` is immutable.
- No self-parenting and no parent cycles.
- **Sibling dependencies only, same Space**: `dependencies` may reference only Tasks with the same `parentTaskId` and the same `spaceId` (Roots may depend on other Roots in the same Space). Cycles are rejected, both at submission and when dependencies are edited.
- Each dependency is a structured `{ taskId, condition }` object. `condition` is `finished` (the default when omitted) or `idle`:
  - `finished` is satisfied only when the prerequisite Task is `finished`. A `failed` or `cancelled` prerequisite never satisfies it, even if it has historical Results, Links, or Artifacts.
  - `idle` is satisfied when the prerequisite has at least one durable Round settled with reason `idle`, or when the prerequisite Task is `finished`. `TaskStatus::Idle` alone never satisfies it: a startup rejection with no Idle Round does not count; a `failed` or `cancelled` prerequisite does not satisfy it unless a durable `idle` Round already did.
- Dependency satisfaction is a deterministic readiness check, not a DAG workflow engine. It is **monotonic**: once an `idle` condition is satisfied by a durable idle Round, later Rounds or cancellation never unsatisfy it. If a prerequisite is cancelled before its condition is met, dependents stay `held`. A prerequisite that already settled an idle Round and is later cancelled still satisfies `idle`.
- The Hub recomputes dependent readiness when a Round settles with reason `idle` and when a prerequisite Task finishes. When every dependency is satisfied, a `held` dependent atomically becomes `queued` and the Hub requests normal Worker wakeup.
- A dependency is not a Space access grant; see [Spaces — Worker Space grants](spaces.md#worker-space-grants).
- An execution parent ends through its own Worker report regardless of its children. [Coordination Tasks](#coordination-only-parents) derive their display from children.

## Ownership

A Task records `ownerWorkerId` as coordination metadata and `createdByWorkerId` as immutable creator provenance. Ownership is not an authorization boundary; takeover, coordination authority, and denial are owned by [Authorization — Task ownership](authorization.md#task-ownership).

## Submission and Readiness

There is **no separate dispatch step**: `submit` authorizes a Task for execution, and `import` authorizes an atomic batch with the same rules. A `draft` is not submitted: creating one authorizes nothing, and `submit`/`import` never create a draft.

| Submitted status | Condition | What the caller observes |
| --- | --- | --- |
| `queued` | Every declared dependency's condition is satisfied (or there are none). | The Task waits for an eligible Worker to claim it. It is claimable immediately. |
| `held` | At least one declared dependency's condition is not satisfied. | The Task names its blocking dependency IDs, statuses, and conditions in `blockedBy`. |

- A prerequisite satisfying its condition releases its waiting siblings; a `cancelled` or `failed` prerequisite **keeps them `held`** unless a durable `idle` Round had already satisfied an `idle` condition. A late settlement reporting `idle` after the Task was already `cancelled` closes its open Round as `cancelled` and never satisfies an `idle` dependency; a Round durably settled as `idle` before cancellation keeps its satisfaction monotonically. `eligibility` and `blockedBy` expose the prerequisite's actual terminal status so a `failed` dependency is distinguishable from `cancelled` or still active.
- Only an explicit authorized action changes a dependency or cancels a dependent. Cancellation never edits the graph or cascades on its own.
- `submit` and `import` are idempotent under `Idempotency-Key`, scoped to the effective caller (the Admin principal or one Worker). A retry by the same caller with the same key and request returns the original receipt(s), even if the Tasks changed since; reusing that key for a different request body returns `409 IdempotencyConflict`; a different caller reusing that key never receives another caller's cached result and performs its own operation instead.

### Edits to an unclaimed Task

While a Task is `draft`, `held`, or `queued` (unclaimed), any `TaskDefinition` field or `dependencies` may be edited (`PATCH /v1/tasks/{id}`) by an Owner-tier Worker or the Admin, except `kind`, `parentTaskId`, `sourceTaskId`, and `clientRef`, which are immutable. A Worker-tier credential is refused with a tier denial; Task owner assignment is coordination metadata and never gates an edit.

## Task Priority

A Task has one claim-order **priority**: `high`, `normal`, or `low`. `normal` is the default and an omitted wire field; an unknown value is `400 InvalidInput`. The value lives in the dedicated `tasks.priority` column as a numeric rank (`0` low, `1` normal, `2` high), never duplicated in the stored definition JSON.

- **Claim order**: the Hub's wakeup scan and the distinct claim-admission scans (`claimableTaskIds`) visit ready `queued` Tasks in `priority DESC, created_at_ms ASC, id ASC` order — `high` before `normal` before `low`, and strict FIFO arrival order within one priority. The order decides which ready Task is hinted first; a claim still commits only for one named Task.
- **Readiness is not negotiable**: a `held` Task whose dependency condition is unsatisfied is never in the claim order regardless of priority. Priority never satisfies a dependency, and an already-claimed Task is never preempted or reordered by a higher-priority submission.
- **No aging or guarantees**: there is no priority aging, weighted score, deadline, reservation, starvation bound, or per-Space priority. A queued `low` Task waits while any eligible `high` or `normal` Task is ahead of it.
- **Editing**: `priority` is an ordinary editable `TaskDefinition` field while the Task is unclaimed (`PATCH /v1/tasks/{id}`), and fixed once the Task is claimed. A draft keeps its priority when triggered; a business retry copies it with the rest of the definition.
- **Role default**: a [Role](collaboration.md#roles-and-readable-handles) may set a default `priority`; submit-time resolution applies it only when the submitted Task omits `priority`. An explicit submit value (including explicit `normal`) wins.
- **Coordination**: a coordination group has no scheduling priority; a non-`normal` `priority` on `kind: "coordination"` is `400 InvalidInput`.

## Draft Capture and Manual Trigger

A `draft` is a normal Task row with a stable Task ID and the stored `draft` status. It uses the ordinary Task read visibility, edit, and cancellation rules, and any Owner-tier Worker or the Admin may edit or trigger it. Draft creation and editing validate every `TaskDefinition` bound except that a blank `prompt` is allowed while it remains a draft. The draft is not executable until an edit supplies a complete definition and it is triggered.

- **Visibility and counts**: a draft appears in the Space, `GET /v1/tasks` (including `?status=draft`), Task detail and tree reads, the Snapshot, and `GET /v1/stats` as its own `tasks.draft` count. It is excluded from the active/queued backlog, `queued.count`, claim admission, and eligibility claimability.
- **No implicit release**: available Workers, free Slots, and satisfied dependencies never release a draft. A draft waits for an explicit manual trigger.
- **Trigger**: `POST /v1/tasks/{id}/trigger` requires `Idempotency-Key` and Owner-tier or Admin coordination authority. It validates the complete executable definition, the listed required capabilities, the referenced Space, and dependency validity before writing. The trigger releases the existing Task ID: it sets `queued` when every dependency condition is already satisfied, otherwise `held`, and returns `{ taskId, status }`. No copy or successor Task is created.
- **Eligible statuses**: only a `draft` can be triggered. A `held`, `queued`, `starting`, `running`, `idle`, `closing`, `finished`, `failed`, or `cancelled` Task returns `409 InvalidTransition`; a cancelled draft is terminal. An incomplete definition is `400 InvalidInput` and leaves the draft unchanged.
- **Replay**: a duplicate `Idempotency-Key` returns the original committed response. A different key against an already released draft is a conflict. Safety comes from the single SQLite writer checking status and preconditions inside the transaction.

## Standalone Schedules

A **Schedule** is a standalone record that creates ordinary Tasks on a due instant. It is not a Task, not a Draft, and has no successor-Draft chain. The TaskDefinition used as the Schedule template is stored on the Schedule row, and each released occurrence creates a normal `queued` (or `held` per dependency readiness) Task with its own immutable creator provenance.

- **Record**: each Schedule has a canonical 16-character `id`, a required `name` (at most 256 characters), an enabled flag, optional UTC Unix millisecond `nextTriggerAtMs`, optional positive whole-second `repeatEverySeconds` (at most 365 days), a TaskDefinition template, and creation/update timestamps. Create, read, list, update, and delete are exposed under `/v1/schedules` and require Owner-tier Worker or Admin coordination authority.
- **Pause and resume**: `enabled: false` pauses a Schedule without deleting it or touching any Task or Draft; `enabled: true` resumes it. Retiming sets or clears `nextTriggerAtMs`; clearing `repeatEverySeconds` makes a Schedule one-shot. A disabled Schedule is never due.
- **Occurrences and dedup**: firing a Schedule is one SQLite transaction that inserts the Task, inserts a `schedule_occurrences` row keyed by `(schedule_id, occurrence_at_ms)`, and advances or clears `nextTriggerAtMs` on the Schedule. The occurrence identity is unique, so a retried, restarted, or concurrent due scan cannot create a second Task for one occurrence. A replay or stale trigger for an already recorded occurrence creates nothing and emits no duplicate event.
- **Recurrence**: a one-shot Schedule clears `nextTriggerAtMs` after firing. A repeating Schedule advances from the scheduled instant by whole intervals to the first occurrence strictly after the firing time, coalescing downtime into one release rather than replaying missed occurrences.
- **Authority and provenance**: schedules are not owned by a Worker as an authorization boundary; creator provenance is recorded on the schedule. Firing creates an ordinary Task with no Task owner assignment (`ownerWorkerId: null`); immutable creator provenance comes from the Schedule creator record.
- **Due work**: on startup and once per second until shutdown, the Hub checks at most 32 due enabled Schedules in `(nextTriggerAtMs, id)` order. Reading due work and firing are serialized by the single SQLite writer; each fired occurrence emits `task.queued` for the wakeup path and `schedule.changed` when the Schedule record advances.
- **Removal**: `DELETE /v1/schedules/{id}` removes the Schedule record; already-created Tasks remain ordinary Tasks. The TaskDefinition schema no longer carries `repeat`, `triggerAtMs`, or `repeatEverySeconds`, and unknown wire fields for them are rejected.

## Lifecycle

A Task is the unit of work; a [Round](#rounds) is the unit of interaction. Every Execution Task has one Hub-owned `status` from ten values:

| Status | Meaning |
| --- | --- |
| `draft` | Captured, visible, and editable, but not authorized for execution. Unclaimable until released by a trigger. |
| `held` | Submitted or triggered, but at least one dependency condition is not satisfied. Not claimable. |
| `queued` | Authorized and readiness-satisfied, waiting for an eligible Worker to claim it. No claim yet. |
| `starting` | The Worker has claimed a Slot. Execution has yet to open a Round. |
| `running` | Actual execution evidence opened a Round. |
| `idle` | No Round is open and the claim is retained. The native execution may still offer live control; Idle is not suspension, requeue, Session restoration, or Slot release. An explicit Interrupt also returns a Task to Idle, regardless of completion policy, while retaining the same execution and Session. |
| `closing` | Close was accepted or automatic closing started. Previously accepted work drains; no new input is accepted. A Round that begins from already-accepted input stays in `closing`. |
| `finished` | The claiming Worker reported handling ended and the claim was released. Not a success/failure verdict. |
| `failed` | Handling ended abnormally (`settle` with reason `terminated`, or a zero-round `terminated` event with a bounded diagnostic); terminal and never a trusted delivery. The claim stays retained until `finish` confirms the execution is gone. |
| `cancelled` | Explicitly cancelled. Terminal. |

The claim spans every Round and Idle boundary. Capacity follows unreleased claims, including those of cancelled Tasks. Only confirmed Finish releases the Slot.

### Legal Transitions

- `draft -> queued` or `draft -> held` (an authorized manual trigger) or `draft -> cancelled`.
- `held -> queued` (a dependency condition became satisfied through Finish or a durable idle Round, or an edit made the Task ready), `queued -> held` (an edit added or reactivated an unsatisfied dependency), or `held -> cancelled`.
- `queued -> starting` (a Worker's committed claim) or `queued -> cancelled`.
- `starting -> running` when actual execution begins and a Round opens; `starting -> idle` when input was conclusively rejected and no Round opened but native control remains usable; `starting -> finished` on an ordinary definite no-launch reported as Finish, or once the Worker has proven the claimed execution gone.
- `starting -> closing` on Close before any Round opens; `running -> idle` on an explicit Interrupt (regardless of completion policy) or on Round settlement under manual completion; `running -> closing` on Close or on ordinary automatic settlement that closes; `idle -> closing` on Close. A proven exit while Idle permits `idle -> finished` without another Round when handling ended normally.
- `starting -> failed`, `idle -> failed`, or `closing -> failed` on a zero-round `terminated` event (for example a spawn failure or a Harness that exits abnormally before Round 1 opens), only while no Round has ever opened (latest Round number `0`). No Round is created and the bounded diagnostic is retained on the Task; this never becomes `finished`.
- `running -> failed` or `closing -> failed` when a Round settles with reason `terminated` (abnormal process/Harness/Worker termination). A `terminated` settlement never becomes `finished`.
- `idle -> running` when an accepted idle input actually begins a new Round, including Round 1 for a zero-Round Idle Task; a rejected idle input leaves the Task `idle` without opening a Round.
- `closing -> finished` when every accepted item is drained, any open Round is settled, and the Worker confirms the execution is gone. Automatic settlement enters `closing` without exposing an intermediate `idle`.
- Any non-terminal state (`draft | held | queued | starting | running | idle | closing`) `-> cancelled`.
- `finished`, `failed`, and `cancelled` are terminal. **`cancelled` is never overwritten or reopened by a later report; `failed` is never overwritten by a later `finish` or telemetry.** A `draft` is never directly finished and is never claimed.

Heartbeats carry liveness and freshness only; they never drive a business transition. Opening and settling a Round each update Task status in the same transaction. Progress, deliverable writes, Activity and Usage alone leave status unchanged. A settled manual execution becomes `idle` and waits for Append, Close, or an existing termination condition. Step start and end come from the [Harness-authored steps](harness-integration.md#progress-steps); even when every step is done, the Task stays `running` until the Round settles.

**Cancellation.** Task-local cancellation is terminal immediately: the Task becomes `cancelled` from every non-terminal state, including `idle`, and is never restored. Cancelling live work retains the claim and Slot until the Worker confirms real termination; a cancel request is not proof of stop and missing events never release the claim. A confirmed Finish after cancellation records actual termination and releases the claim without changing the terminal status. Lifecycle reports already ordered before the cancellation still drain their Round, Result, and Activity facts, but never override the cancelled status. A late settlement reporting `idle` for an already-cancelled Task is accepted to drain the open Round, recorded as `cancelled`, and does not satisfy an `idle` dependency; this also drains non-manual Tasks instead of leaving their ordered report stuck behind `InvalidTransition`. An `idle` Task cancelled while no native control is reachable still keeps its claim until termination is proven.

### Rounds

A Round is a durable child record of a Task, not a separately scheduled resource. It owns a single contiguous interval of actual work, its Progress snapshot, its Round Result and optional Usage.

- **Identity and bounds**: at most one open Round per Task. Numbers are Task-local, monotonic, and start at `1`. A failed start may leave zero Rounds; an abnormal zero-round launch ends through a `terminated` lifecycle event rather than by inventing a Round. A Round starts only on actual execution evidence inside the serialized Worker driver; a claim, heartbeat, Progress update or append acceptance never opens one.
- **Idle boundary**: two successive Rounds are separated by a Worker-observed Idle boundary. Idle is outside any Round, retains the claim, and is the durable `idle` status above. Append/native steers without an intervening Idle stay in the same Round; acceptance is distinct from consumption, and a Steer queued across a Claude Code turn end remains in the same Round. An explicit Interrupt ends the active Round and returns the same live execution to Idle under its existing independent control contract; it never terminates or recreates the Harness Session. No boundary is synthesized from elapsed time, text, Progress, heartbeat samples, or missing events.
- **Settlement**: a Round is a deliverable checkpoint, not proof that the Harness or host is fully quiescent. It settles when both the Harness-native foreground turn has completed and no explicitly tracked child agent with an evidenced identity and parent/child relationship remains active, or when execution concludes through the independent Interrupt, Close, Cancel, timeout or termination rules. Ordinary background shell commands (including builds and tests), long-running servers and services, tail/watch/log monitors and other ordinary asynchronous processes do not block settlement. A Parent summary is not a substitute for the native foreground-turn completion signal, and a still-running ordinary background process does not invalidate a completed foreground turn. Settlement is final for that Round: a late background completion, notification or process event cannot reopen it or mutate its Round Result. A later actual foreground turn belongs to a new Round; a notification alone does not create one. Do not introduce a process taxonomy, process scanner, readiness inference, quiescence timer, general background-task snapshot drain, or generic process manager. `RoundEndReason` is `idle`, `interrupted`, `closed`, `terminated`, `cancelled`, or `timeout`. A `terminated` settlement moves the Task to terminal `failed` and never satisfies or promotes a dependency; a later `finish` releases the retained claim without changing `failed`. A zero-round `terminated` event likewise moves the claimed Task to terminal `failed`, never satisfies or promotes a dependency, and retains the bounded readable diagnostic on the Task. A multi-Round `manual` Task whose earlier Round settled keeps that Round's Result, Links, and Artifacts readable when a later Round terminates into `failed`. An interrupted Round returns the Task to `idle` even under `completionPolicy: auto`; the Worker MUST suppress the ordinary Auto settlement-to-Close path and retain the live execution, Slot and Session for a later Append. A later Append may start another Round in the same live Session, after which ordinary completion-policy behavior applies again. Settlement occurs before Finish for an open Round. A Round is closed deterministically and never attributes later telemetry from a subsequent Round.
- **Dependency boundary**: only a durable settlement with reason `idle` satisfies `condition: idle`. A settlement with reason `interrupted` does not satisfy or promote an Idle dependency, even though the Task status becomes `idle`; a `terminated` settlement or zero-round `terminated` event becomes terminal `failed` and leaves all dependents `held`.
- **Round Result**: optional text stored on the Round itself, not an Activity row. It is null when no result was reported. Settlement never depends on producing it, and Activity failure cannot change it.
- **Progress**: one latest snapshot per Round; step indices are Round-local. Missing Progress leaves the step plan unknown.
- **Usage and tool metrics**: normalized Usage is per Round where attributable; tool metrics record the summed duration of completed tool calls clamped to the Round duration, completed tool-call count, and completed error count. Unknown is absent, never zero. Retained run facts stay independent of usage and tool metrics.
- **Derived Task view**: Task-level Progress is derived from all known Round snapshots, exposing the current Round, observed and settled counts, completed and known steps, active time, and optional aggregate usage. There is no authoritative whole-Task completion percentage, because future scope is unknown.

Automatic and manual completion share this model. Task Result remains the single actively maintained Markdown deliverable, appendable or replaceable across Rounds (see [Deliverables](deliverables.md)); Round Result is distinct from it.

### Archival

Archived is a lifecycle attribute, not an eleventh status; the ten `status` values never change.

- On the first transition into `finished`, `failed`, or `cancelled`, the Hub persists `terminalAtMs`. It is never derived from `updatedAtMs`, and `finishedAtMs` keeps its existing meaning (set only for `finished`; it stays `null` for `failed` and `cancelled`).
- After the fixed [archive delay](storage.md#fixed-constants), the Hub maintenance sweep sets `archivedAtMs` once. Repeated sweeps keep the original stamp, and a Task without `terminalAtMs` (legacy data) is never archived.
- The Hub never physically deletes Task data through this lifecycle; the archive attribute is exposed through the ordinary Task read, the Snapshot summary, and the `archived` filter on `GET /v1/tasks` (see [Hub API — Task list filters and pagination](hub-api.md#task-list-filters-and-pagination)).
- A Worker may remove its own `worker/tasks/<taskId>/` runtime directory only after the fixed [Worker retention period](storage.md#fixed-constants) from the Hub's `archivedAtMs`, under the safety conditions in [Storage — Worker Task-directory retention](storage.md#worker-task-directory-retention).


## Task Definition

Client-supplied fields may be changed only by the pending edits above. `kind`, `parentTaskId`, `sourceTaskId`, and `clientRef` are always immutable.

- **Kind**: `kind` (`execution` by default, or `coordination`; see [Coordination-only Parents](#coordination-only-parents)).
- **Relationships**: `parentTaskId`, `sourceTaskId`, `dependencies` (structured sibling edges `{ taskId, condition }`, each condition `finished` or `idle`).
- **Classification**: `spaceId` (stable identifier of an existing [Space](spaces.md), default `"general"`, retrieval/filter and Prompt scope), optional claim-order `priority` (`high`/`normal`/`low`, default `normal`; see [Task Priority](#task-priority)), `tags` (unchanged, independent free-form labels), optional readable `handle` (1–32 lowercase ASCII letters, digits, or `-`, beginning and ending alphanumeric; reserved words `owner`, `admin`, `all`, and `task` are invalid input; unique per Space across non-terminal Tasks).
- **Role blueprint**: optional submit-time `role` names a [Role](collaboration.md#roles-and-readable-handles); the Hub resolves its defaults into this definition before persistence. The resulting Task is an ordinary immutable snapshot, and later Role edits or deletion never mutate it.
- **Instruction**: `title`, `prompt`, optional `input`, `expectedOutput`, `externalReferences`, `metadata`.
- **Routing**: `requiredCapabilities` (each must name a Hub-listed capability, see [Authorization — Capability list](authorization.md#capability-list)) and Slot choice are **hard** constraints; `preferredWorkerId`, `preferredExecutorKind`, and `preferredExecutorName` (an optional lowercase named `acp` Executor alias) are **soft** preferences the Hub never uses to block a claim.
- **Execution**: optional `preferredModel` (soft pass-through only; omitted when unset, and passed as the Harness's native model flag when that Harness supports one), optional `timeoutSeconds`, optional `completionPolicy` (`auto` or `manual`, default `auto`), opaque `parameters`. A Worker's reported Executor `models` lists are advisory submitter choices; the Hub never validates `preferredModel` against them. The claiming Worker may use an exact `preferredModel` match to prefer one same-kind named ACP instance and always passes the value unchanged to that Harness.


Hub generates and owns: `id`, `rootTaskId`, `depth`, `status`, `ownerWorkerId`, `createdAtMs`, `updatedAtMs`, `finishedAtMs`, the lifecycle stamps `terminalAtMs` and `archivedAtMs`, the claim fields (`claimedWorkerId`, `slotId`, `executorKind`, `claimedAtMs`, `claimReleasedAtMs`, `lastRejectedRequestId`, `cancelState`, `cancelReason`), the optional bounded `failureDiagnostic` captured for a zero-round `terminated` report, `blockedBy`, the Rounds and their derived aggregates, the Task Result, `activityCount`, the run record, and derived subtree counts. The Task Result and Deliverable projection are owned by [Deliverables](deliverables.md); the run record and its fields by [Harness integration — Run record and execution outcome](harness-integration.md#run-record-and-execution-outcome). There is no Task `version`, no stored Task-level Progress or usage aggregate, and no Round count column.

### Concurrency

Task mutations (draft creation, submit, edit, manual trigger, cancel) accept an `Idempotency-Key`. Safety comes from the single SQLite writer checking preconditions (status, claim state) inside each transaction plus the unique claim; among authorized writers the last write wins. There is no optimistic version field and no ownership fence beyond Task ownership itself.

### Minimal Task Definition Example

```json
{
  "title": "Verify the build",
  "prompt": "Run the test suite and update the test steps in the Progress file."
}
```

### Execution completion policy

- `auto` (including omission in existing definitions) closes the Task automatically when the Round settles. `manual` retains the claim, Slot and usable live native control after settlement, exposing `idle`, for further explicit input until graceful Close or an existing termination condition. Idle is availability for input, not evidence of completed work.
- The policy is a TaskDefinition execution field, accepted through the existing creation/import paths, editable only while unclaimed, and copied with the definition on retry. Unknown values are invalid input. No runtime policy switching or Web creation form.
- Manual completion requires `claude`, `codex`, `pi`, or `acp`; Process-only Workers are ineligible. Filter configured Executor kinds for compatibility before applying the existing soft preference/order. A Task with no compatible online Worker remains queued; an incompatible explicit claim cannot commit. See [Wakeup and claim](worker-protocol.md#wakeup-and-claim).
- `timeoutSeconds` remains a whole-execution wall-clock bound from execution start, including every Round, idle period and graceful drain. Append, settlement and Close never pause or reset it. On expiry reject new work, end any open Round with reason `timeout`, and terminate through the existing ProcessRunner safety path, even during drain. Without a configured timeout a usable manual execution may wait indefinitely until authorized Close or an existing termination condition; no idle TTL, inactivity detection, automatic close heuristic or new timer.
- Graceful Close is distinct from Cancel. Only the claiming Worker reports handling ended after existing process-group safety checks. See [Interactive execution](harness-integration.md#interactive-execution) and [Live Task control](hub-api.md#live-task-control).

## Task Bundle Import

- **Task Bundle Import**: A single atomic endpoint `POST /v1/task-bundles/import` submits up to 100 Tasks in one SQLite transaction. Each execution entry may name a [Role](collaboration.md#roles-and-readable-handles); the Hub resolves its defaults and Named Prompt into that entry before local reference resolution and persistence. Explicit entry fields win over the corresponding Role defaults, including an explicit `normal` priority, and the Role's automatic tag joins the entry's tags. Coordination entries cannot name a `role`. Each resolved Task is validated as an executable immutable snapshot. Each Task is authorized with the same readiness rules: those whose dependency conditions are all satisfied after the transaction become `queued` (and appear in `eligibleTaskIds`); the rest stay `held`. It never picks a Worker and never claims a Task. Every resolved `spaceId` must reference an existing [Space](spaces.md).
- **Bundle-local references**: Bundle `parentTaskId` and dependency `taskId` values may name a `clientRef`, or `@<handle>` for another entry in the Bundle that has that `handle` in the referencing Task's resolved Space. A canonical 16-character Hub Task ID in a reference names an existing Task rather than a bundle-local `clientRef`; a `clientRef` that is itself a canonical Hub Task ID is rejected before persistence. Local references resolve after Role defaults and before persistence. An unmatched `@<handle>`, a handle present only outside the referencing Task's Space, a duplicate handle in that Space, a resolved duplicate dependency, or a parent or dependency cycle is invalid input. Every dependency uses the structured `{ taskId, condition }` shape and must name an execution sibling in the same resolved Space.

## Business Retry

A business retry creates a new `held`/`queued` Task linked via `sourceTaskId` and submits it explicitly. It may retry a `finished`, `failed`, or `cancelled` execution Task. Copying or retrying never cancels, replaces, or overwrites the source Task. Every Task starts a fresh native Session; cross-Task continuation passes context explicitly through the Task Result, Artifacts, Links, `sourceTaskId`, and scoped Prompts.

## Coordination-only Parents

Submit or import a Task with immutable `kind: "coordination"` and a title. `kind` defaults to `execution`. Either kind can be a root or child under the same ownership and coordination rules. The shell has no claim, Slot, Worker report, terminal stamp, draft, cancellation, routing, execution options, readable `handle`, `role`, or manual Finish. It may hold descriptive fields including an optional prompt. Any Owner-tier Worker or the Admin may edit those fields at any time.

Read `kind` and `status` together. A nonempty group whose children are all terminal displays `finished`. A child in `starting`, `running`, `idle` or `closing`, or an active nested group, makes it `active`. All other groups, including empty ones, display `pending`. A failed or cancelled child counts as terminal and stays visible in subtree counts. Coordination completion requires every child to be terminal, so a `failed` child also lets a nonempty group display `finished` while its own failure stays visible in the child status and counts. Follow only coordination children recursively. An execution child contributes its own state even if it has children. New unfinished children change the projection immediately. No parent writes or scheduling occur.

Status filters, fleet status totals and subtree counters count executions only. Unfiltered lists and snapshots include both kinds. Coordination groups have no terminal timestamp, so archival sweeps leave them in place even when all children have been archived. `archived=only` selects executions. Only execution siblings in the same Space can depend on each other. Name the individual known prerequisite IDs explicitly. Adding more children never changes those edges. A failed or cancelled execution still blocks dependents unless a durable idle Round already satisfied an `idle` condition. Keep already claimed work as execution and use an explicit follow-up sibling when useful.
