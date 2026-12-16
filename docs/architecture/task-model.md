# Task Model

A **Task** is the durable unit of work owned by Hub, and the single identity of a Hub-to-Worker handoff. A Subtask is an ordinary Task with `parentTaskId` set.
A Task is claimed at most once; the claim records the executing Worker and Slot in the Task's `task_claims` association and retains it across Rounds and Idle. `preferredWorkerId` is a soft routing preference and never grants assignment, execution authority, or read visibility.
A `draft` Task captures reusable work without authorizing execution. It has a stable Task ID from creation, is visible and editable like any unclaimed Task, and is released by an authorized manual or scheduled trigger. Drafts are never claimed implicitly.
Harness Sessions and Harness-managed Workspaces are private to the Harness and are not Task fields or Myrlet identities. A Task's [Space](spaces.md) is a Myrlet logical grouping with at most one optional [Space Prompt](context.md#scoped-prompts), never a Harness Workspace or filesystem workspace.

## Task Tree and Dependencies

- A Task Tree has at most **5 levels** including the Root (`depth` 1..=5).
- A Root has `parentTaskId: null` and `rootTaskId == taskId`. `parentTaskId` is immutable.
- No self-parenting and no parent cycles.
- **Sibling dependencies only, same Space**: `dependencies` may reference only Tasks with the same `parentTaskId` and the same `spaceId` (Roots may depend on other Roots in the same Space). Cycles are rejected, both at submission and when dependencies are edited.
- Each dependency is a structured `{ taskId, condition }` object. `condition` is `finished` (the default when omitted) or `idle`:
  - `finished` is satisfied only when the prerequisite Task is `finished`.
  - `idle` is satisfied when the prerequisite has at least one durable Round settled with reason `idle`, or when the prerequisite Task is `finished`. `TaskStatus::Idle` alone never satisfies it: a startup rejection with no Idle Round does not count.
- Dependency satisfaction is a deterministic readiness check, not a DAG workflow engine. It is **monotonic**: once an `idle` condition is satisfied by a durable idle Round, later Rounds or cancellation never unsatisfy it. If a prerequisite is cancelled before its condition is met, dependents stay `held`. A prerequisite that already settled an idle Round and is later cancelled still satisfies `idle`.
- The Hub recomputes dependent readiness when a Round settles with reason `idle` and when a prerequisite Task finishes. When every dependency is satisfied, a `held` dependent atomically becomes `queued` and the Hub requests normal Worker wakeup.
- A dependency is not a Space access grant; see [Spaces — Worker Space grants](spaces.md#worker-space-grants).
- An execution parent ends through its own Worker report regardless of its children. [Coordination Tasks](#coordination-only-parents) derive their display from children.

## Ownership

A Task records its owner as `ownerWorkerId`. Ownership authority, inheritance, takeover, stored vs effective owner, and denial are owned by [Authorization — Task ownership](authorization.md#task-ownership).

## Submission and Readiness

There is **no separate dispatch step**: `submit` authorizes a Task for execution, and `import` authorizes an atomic batch with the same rules. A `draft` is not submitted: creating one authorizes nothing, and `submit`/`import` never create a draft.

| Submitted status | Condition | What the caller observes |
| --- | --- | --- |
| `queued` | Every declared dependency's condition is satisfied (or there are none). | The Task waits for an eligible Worker to claim it. It is claimable immediately. |
| `held` | At least one declared dependency's condition is not satisfied. | The Task names its blocking dependency IDs, statuses, and conditions in `blockedBy`. |

- A prerequisite satisfying its condition releases its waiting siblings; a `cancelled` prerequisite **keeps them `held`** unless a durable `idle` Round had already satisfied an `idle` condition. A late settlement reporting `idle` after the Task was already `cancelled` closes its open Round as `cancelled` and never satisfies an `idle` dependency; a Round durably settled as `idle` before cancellation keeps its satisfaction monotonically.
- Only an explicit authorized action changes a dependency or cancels a dependent. Cancellation never edits the graph or cascades on its own.
- `submit` and `import` are idempotent under `Idempotency-Key`, scoped to the effective caller (the Admin principal or one Worker). A retry by the same caller with the same key and request returns the original receipt(s), even if the Tasks changed since; reusing that key for a different request body returns `409 IdempotencyConflict`; a different caller reusing that key never receives another caller's cached result and performs its own operation instead.

### Edits to an unclaimed Task

While a Task is `draft`, `held`, or `queued` (unclaimed), any `TaskDefinition` field or `dependencies` may be edited (`PATCH /v1/tasks/{id}`) by a principal with authority on the Task, except `kind`, `parentTaskId`, `sourceTaskId`, and `clientRef`, which are immutable. The Hub merges supplied fields inside the transaction, including individual `routing` and `execution` fields. Omission preserves the stored value. Null clears `input`, `expectedOutput`, optional preferences or `timeoutSeconds`. Arrays and opaque maps replace their entire field. Only a changed dependency set triggers sibling, same-Space, and cycle checks, edge replacement and readiness recomputation. A `draft` is the one exception to the executable-definition requirement: its `prompt` may stay blank, and no edit releases it from `draft`. There is no version fence: the single SQLite writer checks the Task is still unclaimed inside the transaction, and among authorized writers the last write wins. An edit that races a claim fails with `409 InvalidTransition`, so a claimed Task keeps the execution context it was claimed with.

## Draft Capture, Trigger, and Repeat

A `draft` is a normal Task row with a stable Task ID and the stored `draft` status. It uses the ordinary Task ownership, read visibility, edit, and cancellation rules. Draft creation and editing validate every `TaskDefinition` bound except that an unscheduled draft may have a blank `prompt`. Arming and triggering require a complete definition.

- **Visibility and counts**: a draft appears in the Space, `GET /v1/tasks` (including `?status=draft`), Task detail and tree reads, the Snapshot, and `GET /v1/stats` as its own `tasks.draft` count. It is excluded from the active/queued backlog, `queued.count`, `dependencyReady`, wakeup selection, and claim candidates.
- **No implicit release**: available Workers, free Slots and satisfied dependencies never release a draft. An unscheduled draft waits for manual trigger.
- **Trigger**: `POST /v1/tasks/{id}/trigger` requires `Idempotency-Key` and the same Task write authority as an edit. It validates the complete executable definition, the listed required capabilities, the referenced Space, and dependency validity before writing. It then applies the ordinary [readiness rule](#submission-and-readiness) at that moment: every declared dependency condition already satisfied gives `queued`, otherwise `held`. The existing Task ID never changes; a Worker claim then moves it to `starting` as usual.
- **Eligible statuses**: only a `draft` can be triggered. A `held`, `queued`, `starting`, `running`, `idle`, `closing`, `finished`, or `cancelled` Task returns `409 InvalidTransition`; a cancelled draft is terminal. An incomplete definition is `400 InvalidInput` and leaves the Task `draft`.
- **Repeat**: a draft may set `repeat` (default `false`). A repeat draft's successful trigger releases the original ID and creates **exactly one** successor draft in the same SQLite transaction. The response returns `{ taskId, status, nextDraftId }`; for an ordinary draft `nextDraftId` is `null`. The successor is immediately visible, independently editable, and may stay a draft indefinitely. Triggering it later releases it and creates the next draft. Finishing, cancelling, or failing the released Task never triggers the successor.
- **Atomicity and replay**: definition validation, the draft transition, and successor creation commit or roll back together. An invalid definition or failed successor insert leaves the original `draft` with no extra Task. Idempotency is caller-scoped: a retry with the same key returns the original receipt including the same `nextDraftId`; two concurrent requests with different keys can perform the draft transition at most once, and the loser receives `409 InvalidTransition`.
- **Scheduled trigger**: `triggerAtMs` is a nonnegative UTC Unix millisecond instant. `repeatEverySeconds` requires both `repeat` and an instant. It is a positive whole number of seconds. All timestamps and interval arithmetic must fit signed 64-bit milliseconds. Reject schedules on submit, import and non-draft edits. On a draft patch, omission preserves a field, `null` clears it, and clearing the instant clears both. See [standing authority](authorization.md#task-ownership).
- **Due work**: on startup and once per second until shutdown, the Hub checks at most 32 due drafts in `(triggerAtMs, id)` order. The single writer rechecks status, time, authority and executable validity before using the manual release transaction. The first committed edit, cancellation or release determines the state seen by the next operation. Disarm an invalid grant or definition, log the reason without content and invalidate the editable draft. Storage failures roll back and can be retried. Only committed changes publish hints and wake Workers.
- **Recurrence**: both trigger paths consume the scheduled occurrence, even when triggered early. With an interval, advance from the scheduled instant by at least one whole interval to the first occurrence strictly after release, coalescing downtime into one release. Without an interval the successor is manual. Releases can overlap earlier executions. Cancel the remaining draft to stop recurrence.

### Successor field-copy rules

The successor is a new Task. Its exact field treatment is:

| Field group | Rule |
| --- | --- |
| `id` | Fresh Hub-generated Task ID. |
| `createdAtMs`, `updatedAtMs` | Fresh timestamps from the trigger transaction. |
| `status` | `draft`. |
| `ownerWorkerId` | Copied from the released draft. An Admin-created draft keeps `null`. |
| `rootTaskId`, `depth` | A child successor keeps the released draft's `rootTaskId` and `depth`. A root successor is its own tree root, so its `rootTaskId` is the new ID and its `depth` is `1`. The successor is a sibling copy, not a child. |
| `parentTaskId`, `sourceTaskId`, `dependencies` | Copied verbatim, preserving normal tree, sibling, and dependency validity. |
| `spaceId` | Copied verbatim. |
| `tags`, `title`, `prompt`, `input`, `expectedOutput`, `externalReferences`, `metadata` | Copied verbatim. |
| `routing` | Copied verbatim, including hard `requiredCapabilities` and soft preferences. |
| `execution` | Copied verbatim. |
| `triggerAtMs`, `repeatEverySeconds` | Clear on release or cancellation. Apply the recurrence rule above to the successor. |
| `repeat` | Copied verbatim, so a repeat chain can continue. |
| `clientRef` | Cleared to `null`; it is a bundle-local correlation of the original submission and is not reused by a new Task. |
| `blockedBy`, `subtree` | Derived from stored rows; never copied. |
| Claim and Slot (`claimedWorkerId`, `slotId`, `executorKind`, `claimedAtMs`, claim context snapshot) | Never copied. |
| Runtime and evidence (`cancelState`, `cancelReason`, `finishedAtMs`, `terminalAtMs`, `archivedAtMs`, Rounds, Progress, Task Result, Artifacts/Links, Activity count and items, run record, raw archive) | Never copied. |
| Idempotency keys | Never copied; the trigger keeps its own caller-scoped key. |

An edit to the successor affects only the successor and the drafts copied from it later; the released Task's definition and evidence are untouched.

## Lifecycle

A Task is the unit of work; a [Round](#rounds) is the unit of interaction. Every Execution Task has one Hub-owned `status` from nine values:

| Status | Meaning |
| --- | --- |
| `draft` | Captured, visible, and editable, but not authorized for execution. Unclaimable until released by a trigger. |
| `held` | Submitted or triggered, but at least one dependency condition is not satisfied. Not claimable. |
| `queued` | Authorized and readiness-satisfied, waiting for an eligible Worker to claim it. No claim yet. |
| `starting` | The Worker has claimed a Slot or accepted input from Idle. Execution has yet to open a Round. |
| `running` | Actual execution evidence opened a Round. |
| `idle` | No Round is open and the claim is retained. The native execution may still offer live control; Idle is not suspension, requeue, Session restoration, or Slot release. |
| `closing` | Close was accepted or automatic closing started. Previously accepted work drains; no new input is accepted. A Round that begins from already-accepted input stays in `closing`. |
| `finished` | The claiming Worker reported handling ended and the claim was released. Not a success/failure verdict. |
| `cancelled` | Explicitly cancelled. Terminal. |

The claim spans every Round and Idle boundary. Capacity follows unreleased claims, including those of cancelled Tasks. Only confirmed Finish releases the Slot.

### Legal Transitions

- `draft -> queued` or `draft -> held` (an authorized manual or scheduled trigger) or `draft -> cancelled`.
- `held -> queued` (a dependency condition became satisfied through Finish or a durable idle Round, or an edit made the Task ready), `queued -> held` (an edit added or reactivated an unsatisfied dependency), or `held -> cancelled`.
- `queued -> starting` (a Worker's committed claim) or `queued -> cancelled`.
- `starting -> running` when actual execution begins and a Round opens; `starting -> idle` when input was conclusively rejected and no Round opened but native control remains usable; `starting -> finished` on a definite no-launch, or once the Worker has proven the claimed execution gone.
- `starting -> closing` on Close before any Round opens; `running -> idle` on Round settlement under manual completion; `running -> closing` on Close or on automatic settlement that closes; `idle -> closing` on Close. A proven exit while Idle permits `idle -> finished` without another Round.
- `idle -> starting` when an accepted idle input is handed to the serialized driver; a rejected idle input returns `starting -> idle` without opening a Round.
- `closing -> finished` when every accepted item is drained, any open Round is settled, and the Worker confirms the execution is gone. Automatic settlement enters `closing` without exposing an intermediate `idle`.
- Any non-terminal state (`draft | held | queued | starting | running | idle | closing`) `-> cancelled`.
- `finished` and `cancelled` are terminal. **`cancelled` is never overwritten or reopened by a later report.** A `draft` is never directly finished and is never claimed.

Heartbeats carry liveness and freshness only; they never drive a business transition. Opening and settling a Round each update Task status in the same transaction. Progress, deliverable writes, Activity and Usage alone leave status unchanged. A settled manual execution becomes `idle` and waits for Append, Close, or an existing termination condition. Step start and end come from the [Harness-authored steps](harness-integration.md#progress-steps); even when every step is done, the Task stays `running` until the Round settles.

**Cancellation.** Task-local cancellation is terminal immediately: the Task becomes `cancelled` from every non-terminal state, including `idle`, and is never restored. Cancelling live work retains the claim and Slot until the Worker confirms real termination; a cancel request is not proof of stop and missing events never release the claim. A confirmed Finish after cancellation records actual termination and releases the claim without changing the terminal status. Lifecycle reports already ordered before the cancellation still drain their Round, Result, and Activity facts, but never override the cancelled status. A late settlement reporting `idle` for an already-cancelled Task is accepted to drain the open Round, recorded as `cancelled`, and does not satisfy an `idle` dependency; this also drains non-manual Tasks instead of leaving their ordered report stuck behind `InvalidTransition`. An `idle` Task cancelled while no native control is reachable still keeps its claim until termination is proven.

### Rounds

A Round is a durable child record of a Task, not a separately scheduled resource. It owns a single contiguous interval of actual work, its Progress snapshot, its Round Result and optional Usage.

- **Identity and bounds**: at most one open Round per Task. Numbers are Task-local, monotonic, and start at `1`. A failed start may leave zero Rounds. A Round starts only on actual execution evidence inside the serialized Worker driver; a claim, heartbeat, Progress update or append acceptance never opens one.
- **Idle boundary**: two successive Rounds are separated by a Worker-observed Idle boundary. Idle is outside any Round, retains the claim, and is the durable `idle` status above. Running Append/Steer/native follow-ups without an intervening Idle stay in the same Round. No boundary is synthesized from elapsed time, text, Progress, heartbeat samples, or missing events.
- **Settlement**: a Round settles when all accepted work is drained and the execution becomes idle, or ends when execution conclusively terminates. `RoundEndReason` is `idle`, `closed`, `terminated`, `cancelled`, or `timeout`. Settlement occurs before Finish for an open Round. A Round is closed deterministically and never attributes later telemetry from a subsequent Round.
- **Round Result**: optional text stored on the Round itself, not an Activity row. It is null when no result was reported. Settlement never depends on producing it, and Activity failure cannot change it.
- **Progress**: one latest snapshot per Round; step indices are Round-local. Missing Progress leaves the step plan unknown.
- **Usage**: normalized per Round where attributable. Unknown is not zero. Retained run facts stay independent of usage.
- **Derived Task view**: Task-level Progress is derived from all known Round snapshots, exposing the current Round, observed and settled counts, completed and known steps, active time, and optional aggregate usage. There is no authoritative whole-Task completion percentage, because future scope is unknown.

Automatic and manual completion share this model. Task Result remains the single actively maintained Markdown deliverable, appendable or replaceable across Rounds (see [Deliverables](deliverables.md)); Round Result is distinct from it.

### Task Inputs

A Task-directed `followUp` is a **durable Task input**. Accepted inputs live in the Hub's
`task_inputs` table, which is the single source of truth for their content, provenance,
delivery state and correlation. The Admin notification Inbox (`inbox_messages`) is unchanged
and separate: it is never a Task input store, and Task inputs are never copied into it.
`steer` is not a Task input and is never persisted.

**Identity and authorization.** A Task is the business sender and recipient of Task-to-Task
collaboration; Admin may also submit an input where authorized. A Worker is never a business
sender or recipient — its authenticated identity is retained only as the
`createdByWorkerId` audit/execution context. A Task-originated input persists `sourceTaskId`
and, when available, `sourceRoundNumber` derived from the source Task's open Round. The Hub
validates that a Worker-supplied `sourceTaskId` is a Task the authenticated Worker actively
claims with a live execution status; a Worker cannot spoof another Task. Authorization for
submission, read and explicit resolution is owned by [Authorization — Task input
authorization](authorization.md#task-input-authorization).

**Acceptance and identity.** `POST /v1/tasks/{id}/control` with `operation: append` and
`delivery: followUp` (the default Append behavior) persists the input transactionally in
`task_inputs` before any delivery is attempted; that commit is the durable acceptance
boundary. `POST /v1/tasks/{id}/inputs` is the direct submission surface for the same durable
input and returns the persisted input record. Each input has a Hub-generated stable `id`
(`inp_` followed by 32 lowercase hex characters), the caller-chosen `requestId` (unique per
target Task; replay with the same payload returns the stored row, a different payload under
the same identity is `requestIdReused`), the target Task, content, optional `afterRound`,
provenance and timestamps. Replaying an accepted request returns its original input record
even after its delivery state changed.

**Delivery states.** The normal lifecycle is minimal: `pending` (durably stored, not yet
confirmed accepted by the Worker Runtime), `delivered` (Worker Runtime durably accepted the
batch and the row is correlated to its `targetRoundNumber`) and `settled` (the correlated
target Round ended). The exceptional outcomes are `failed` (delivery was definitively
rejected or cannot proceed, with the reason retained) and `uncertain` (the system cannot
determine whether the Harness side effect occurred; evidence is retained and the batch is
never replayed automatically). Batch assignment (`batchId`) on a `pending` row is delivery
correlation metadata, not a third state or a competing state machine; no separate batch
table exists.

**Batching and delivery.** Persistence wakes the Hub's in-memory Task input delivery path;
an unchanged Hub start also reconciles persisted `pending` rows and assigned batches. When
the target Task has an eligible active execution or is being started from Idle, one SQLite
writer transaction selects all eligible `pending` inputs for that Task and assigns them a
shared `batchId`: the stable `requestId` of the first selected input in that batch. Every row
in the batch shares that identity, it stays fixed across retries and crash recovery, and it
is used as the Worker Control `requestId` (and therefore as `Round.requestId` when the batch
opens a Round from Idle, preserving single-input correlation). An already-assigned
pending batch keeps its exact membership and identity across retries and Hub crash
recovery, so recovery never creates a duplicate batch identity. The transaction is the
claim boundary: concurrent drain attempts cannot claim the same pending rows into different
batches. A temporary Worker-offline or control-busy condition leaves rows `pending` and
retries on the next relevant runtime/lifecycle wakeup; no periodic polling subsystem exists.

The batch is delivered as one Worker Control Follow-up payload using `batchId` as the
control `requestId`, so the Worker Runtime's existing request-ID dedupe covers repeated
deliveries of the same batch. The combined message preserves each input's identity and
source Task/source Round provenance, and every distinct persisted input remains individually
identifiable in its `task_inputs` row. A batch may contain multiple inputs and is associated
with one target Round; one input does not require one new Round. Inputs accepted into a
running Round may be consumed within that Round; inputs delivered to an Idle Task use the
existing Idle Append path to start the next Round in the same retained claim, Slot and
native execution, without requeueing or claiming again. The target Round correlation uses the
Worker reply's `roundNumber` (the open Round or the anticipated next Round) and the durable
`Round.requestId` naming the batch that actually opened an Idle-started Round.

When the Worker Runtime accepts the batch, the rows are marked `delivered` and their
`targetRoundNumber` is persisted. When that target Round ends, every delivered row correlated
to it is marked `settled` in the same Round-settlement transaction. Round lifecycle evidence
remains authoritative: acceptance is not execution evidence and never creates a Round,
changes Task status, releases a claim, alters Dependency semantics or settles an input. A
Worker conclusion that an idle input never started its Round (`rejected` lifecycle) marks
the batch `failed`; no invented Round or settlement follows.

**Task state × `followUp` behavior.** Rejections are explicit; acceptance never changes Task
status:

| Target Task state | Decision | Behavior |
| --- | --- | --- |
| `draft` | Reject | Not authorized for execution; explicitly Trigger it first. |
| `held` | Accept | Persist `pending`; do not bypass dependencies. Wait for normal readiness promotion to `queued`. |
| `queued` | Accept | Persist `pending`; wait for the normal Worker claim and execution startup. |
| `starting` | Accept | Persist `pending`; wait until the execution can safely accept Follow-up input. |
| `running` | Accept | Persist and batch-drain through the existing Harness Follow-up path when safe; inputs may remain in the current Round, or a definitive unsupported outcome becomes `failed`. |
| `idle` | Accept | Persist and deliver through the existing Append path to start the next Round; retain the existing Worker claim, Slot and execution without requeueing. |
| `closing` | Reject new inputs | Previously accepted inputs still drain through the existing graceful Close contract. |
| `finished` / `cancelled` | Reject | Never implicitly reopen a terminal Task. |

Additional rules:

- A `held` input remains `pending` even if a prerequisite is cancelled; inputs never change
  Dependency satisfaction or readiness. The Owner changes dependencies or cancels the target
  Task instead.
- `queued` and `starting` inputs are durable and are never delivered by bypassing the normal
  claim/start lifecycle.
- A temporary Worker-offline or control-busy condition is not a definitive delivery failure;
  the input stays `pending` and retries on the next relevant runtime/lifecycle wakeup.
- A definitive capability mismatch or unsupported Follow-up (for example a Process Executor,
  or the Harness refusing the active-turn Follow-up) is an explicit `failed` outcome, not a
  silently stuck pending input.
- New inputs to `closing`, `finished` and `cancelled` are rejected; previously accepted
  inputs on a closing Task drain under the existing graceful Close rules.
- Terminal Tasks fail any still-pending accepted input with an explicit terminal reason; an
  `uncertain` row is never silently converted or replayed.

**Exceptional batch policy.** A `failed` or `uncertain` batch never blocks later independent
`pending` inputs for the same Task: selection only considers `pending` rows and strict FIFO
ordering is not guaranteed. `failed` records a stable reason and moves on. `uncertain` keeps
the original batch/input identity and available evidence and is never automatically replayed;
it requires explicit Owner resolution scoped to that batch only — confirm consumed (settle
it), discard (fail it as discarded), or explicitly retry while acknowledging possible
duplicate execution (replay its preserved batch identity). Resolution never pauses or
reorders unrelated pending inputs and never changes the Task lifecycle. The minimal CLI
inspection/resolution surface is a thin wrapper over the Hub's Task input routes; no broad
Inbox-management command suite exists.

### Archival

Archived is a lifecycle attribute, not a tenth status; the nine `status` values never change.

- On the first transition into `finished` or `cancelled`, the Hub persists `terminalAtMs`. It is never derived from `updatedAtMs`, and `finishedAtMs` keeps its existing meaning (set only for `finished`).
- After the fixed [archive delay](storage.md#fixed-constants), the Hub maintenance sweep sets `archivedAtMs` once. Repeated sweeps keep the original stamp, and a Task without `terminalAtMs` (legacy data) is never archived.
- The Hub never physically deletes Task data through this lifecycle; the archive attribute is exposed through the ordinary Task read, the Snapshot summary, and the `archived` filter on `GET /v1/tasks` (see [Hub API — Task list filters and pagination](hub-api.md#task-list-filters-and-pagination)).
- A Worker may remove its own `worker/tasks/<taskId>/` runtime directory only after the fixed [Worker retention period](storage.md#fixed-constants) from the Hub's `archivedAtMs`, under the safety conditions in [Storage — Worker Task-directory retention](storage.md#worker-task-directory-retention).

## Task Definition

Client-supplied fields may be changed only by the pending edits above. `kind`, `parentTaskId`, `sourceTaskId`, and `clientRef` are always immutable.

- **Kind**: `kind` (`execution` by default, or `coordination`; see [Coordination-only Parents](#coordination-only-parents)).
- **Relationships**: `parentTaskId`, `sourceTaskId`, `dependencies` (structured sibling edges `{ taskId, condition }`, each condition `finished` or `idle`).
- **Classification**: `spaceId` (stable identifier of an existing [Space](spaces.md), default `"general"`, retrieval/filter and Prompt scope), `tags` (unchanged, independent free-form labels).
- **Instruction**: `title`, `prompt`, optional `input`, `expectedOutput`, `externalReferences`, `metadata`.
- **Routing**: `requiredCapabilities` (each must name a Hub-listed capability, see [Authorization — Capability list](authorization.md#capability-list)) and Slot choice are **hard** constraints; `preferredWorkerId`, `preferredRole`, `preferredExecutorKind` are **soft** preferences the Hub never uses to block a claim.
- **Execution**: optional `preferredModel` (soft pass-through only; omitted when unset, and passed as the Harness's native model flag when that Harness supports one), optional `timeoutSeconds`, optional `completionPolicy` (`auto` or `manual`, default `auto`), opaque `parameters`. A Worker's reported Executor `models` lists are advisory submitter choices; the Hub neither validates `preferredModel` against them nor uses it for routing.
- **Drafting**: `repeat` (default `false`) controls [successor creation](#draft-capture-trigger-and-repeat). The Hub consults it only while the Task is a `draft`; `submit` and `import` carry the field but never act on it.

Hub generates and owns: `id`, `rootTaskId`, `depth`, `status`, `ownerWorkerId`, `createdAtMs`, `updatedAtMs`, `finishedAtMs`, the lifecycle stamps `terminalAtMs` and `archivedAtMs`, the claim fields (`claimedWorkerId`, `slotId`, `executorKind`, `claimedAtMs`, `claimReleasedAtMs`, `lastRejectedRequestId`, `cancelState`, `cancelReason`), `blockedBy`, the Rounds and their derived aggregates, the Task Result, `activityCount`, the run record, and derived subtree counts. The Task Result and Deliverable projection are owned by [Deliverables](deliverables.md); the run record and its fields by [Harness integration — Run record and execution outcome](harness-integration.md#run-record-and-execution-outcome). There is no Task `version`, no stored Task-level Progress or usage aggregate, and no Round count column.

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
- The policy is a TaskDefinition execution field, accepted through the existing creation/import paths, editable only while unclaimed, and copied with the definition on retry/repeat. Unknown values are invalid input. No runtime policy switching or Web creation form.
- Manual completion requires `claude`, `codex` or `pi`; Process-only Workers are ineligible. Filter configured Executor kinds for compatibility before applying the existing soft preference/order. A Task with no compatible online Worker remains queued; an incompatible explicit claim cannot commit. See [Wakeup and claim](worker-protocol.md#wakeup-and-claim).
- `timeoutSeconds` remains a whole-execution wall-clock bound from execution start, including every Round, idle period and graceful drain. Append, settlement and Close never pause or reset it. On expiry reject new work, end any open Round with reason `timeout`, and terminate through the existing ProcessRunner safety path, even during drain. Without a configured timeout a usable manual execution may wait indefinitely until authorized Close or an existing termination condition; no idle TTL, inactivity detection, automatic close heuristic or new timer.
- Graceful Close is distinct from Cancel. Only the claiming Worker reports handling ended after existing process-group safety checks. See [Interactive execution](harness-integration.md#interactive-execution) and [Live Task control](hub-api.md#live-task-control).

## Task Bundle Import

- **Task Bundle Import**: A single atomic endpoint `POST /v1/task-bundles/import` submits up to 100 Tasks in one SQLite transaction, resolving bundle-local `clientRef` parent and sibling dependency references. A `clientRef` that is itself a canonical 16-character Hub Task ID is rejected before persistence. Each Task is authorized with the same readiness rules: those whose dependency conditions are all satisfied after the transaction become `queued` (and appear in `eligibleTaskIds`); the rest stay `held`. It never picks a Worker and never claims a Task. Every `spaceId` must reference an existing [Space](spaces.md); every dependency uses the structured `{ taskId, condition }` shape and stays within one Space.

## Business Retry

A business retry creates a new `held`/`queued` Task linked via `sourceTaskId` and submits it explicitly. Copying or retrying never cancels, replaces, or overwrites the source Task. Every Task starts a fresh native Session; cross-Task continuation passes context explicitly through the Task Result, Artifacts, Links, `sourceTaskId`, and scoped Prompts.

## Coordination-only Parents

Submit or import a Task with immutable `kind: "coordination"` and a title. `kind` defaults to `execution`. Either kind can be a root or child under the same ownership rules. The shell has no claim, Slot, Worker report, terminal stamp, draft, repeat, cancellation, routing, execution options or manual Finish. It may hold descriptive fields including an optional prompt. Its owner may edit those fields at any time.

Read `kind` and `status` together. A nonempty group whose children are all terminal displays `finished`. A child in `starting`, `running`, `idle` or `closing`, or an active nested group, makes it `active`. All other groups, including empty ones, display `pending`. A cancelled child counts as terminal and stays visible in subtree counts. Follow only coordination children recursively. An execution child contributes its own state even if it has children. New unfinished children change the projection immediately. No parent writes or scheduling occur.

Status filters, fleet status totals and subtree counters count executions only. Unfiltered lists and snapshots include both kinds. Coordination groups have no terminal timestamp, so archival sweeps leave them in place even when all children have been archived. `archived=only` selects executions. Only execution siblings in the same Space can depend on each other. Name the individual known prerequisite IDs explicitly. Adding more children never changes those edges. A cancelled execution still blocks dependents unless a durable idle Round already satisfied an `idle` condition. Keep already claimed work as execution and use an explicit follow-up sibling when useful.
