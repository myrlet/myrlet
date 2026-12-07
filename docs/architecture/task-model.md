# Task Model

A **Task** is the durable unit of work owned by Hub, and the single identity of a Hub-to-Worker handoff. A Subtask is an ordinary Task with `parentTaskId` set.
A Task is claimed at most once; the claim records the executing Worker and Slot on the Task itself. `preferredWorkerId` is a soft routing preference and never grants assignment, execution authority, or read visibility.
Harness Sessions and Harness-managed Workspaces are private to the Harness and are not Task fields or Myrlet identities. A Task's [Space](spaces.md) is a Myrlet logical grouping with at most one optional [Space Prompt](context.md#scoped-prompts), never a Harness Workspace or filesystem workspace.

## Task Tree and Dependencies

- A Task Tree has at most **5 levels** including the Root (`depth` 1..=5).
- A Root has `parentTaskId: null` and `rootTaskId == taskId`. `parentTaskId` is immutable.
- No self-parenting and no parent cycles.
- **Sibling dependencies only**: `dependencies` may reference only Tasks with the same `parentTaskId` (Roots may depend on other Roots). Cycles are rejected, both at submission and when dependencies are edited.
- Dependency satisfaction is a deterministic readiness check, not a DAG workflow engine: a declared dependency is satisfied **only** when its status is `finished`.
- **Parent vs. subtree**: Creating Subtasks does not finish a Parent. A claimed Parent ends via its Worker's `finished` report; a coordination-only Parent that was never claimed may be explicitly marked `finished` via `POST /v1/tasks/{id}/finish` (never fabricating a Worker report). Subtree counts are derived views and never change the Parent's status.

## Ownership

A Task records its owner as `ownerWorkerId`. Ownership authority, inheritance, takeover, stored vs effective owner, and denial are owned by [Authorization — Task ownership](authorization.md#task-ownership).

## Submission and Readiness

There is **no separate dispatch step**: `submit` authorizes a Task for execution, and `import` authorizes an atomic batch with the same rules.

| Submitted status | Condition | What the caller observes |
| --- | --- | --- |
| `queued` | Every declared dependency is already `finished` (or there are none). | The Task waits for an eligible Worker to claim it. It is claimable immediately. |
| `held` | At least one declared dependency has any other status, including `cancelled`. | The Task names its blocking dependency IDs and statuses in `blockedBy`. |

- A `finished` prerequisite releases its waiting siblings; a `cancelled` prerequisite **keeps them `held`**.
- Only an explicit authorized action changes a dependency or cancels a dependent. Cancellation never edits the graph or cascades on its own.
- `submit` and `import` are idempotent under `Idempotency-Key`, scoped to the effective caller (the Admin principal or one Worker). A retry by the same caller with the same key and request replays the originally committed Task(s); a different caller reusing that key never receives another caller's cached result and performs its own operation instead.

### Edits to an unclaimed Task

While a Task is `held` or `queued` (unclaimed), any `TaskDefinition` field or `dependencies` may be edited (`POST /v1/tasks/{id}`) by a principal with authority on the Task, except `parentTaskId`, `sourceTaskId`, and `clientRef`, which are immutable. The Hub revalidates sibling rules, rejects cycles, recomputes `held` ⇄ `queued`, and reissues wakeups. There is no version fence: the single SQLite writer checks the Task is still unclaimed inside the transaction, and among authorized writers the last write wins. An edit that races a claim fails with `409 InvalidTransition`, so a claimed Task keeps the execution context it was claimed with.

## Lifecycle

Every Task has one Hub-owned `status` from five values:

| Status | Meaning |
| --- | --- |
| `held` | Submitted, but at least one dependency is not `finished`. Not claimable. |
| `queued` | Authorized and readiness-satisfied, waiting for an eligible Worker to claim it. No claim yet. |
| `dispatched` | A Worker claimed the Task; the Task records its `claimedWorkerId` and `slotId`. |
| `finished` | The claiming Worker reported that handling ended (or an authorized principal finished a coordination-only Task). Not a success/failure verdict. |
| `cancelled` | Explicitly cancelled. Terminal. |

### Legal Transitions

- `held -> queued` (a dependency `finished` or an edit made the Task ready) or `held -> cancelled`.
- `queued -> dispatched` (a Worker's committed claim) or `queued -> cancelled`.
- `held` or `queued` -> `finished` **only** via `POST /v1/tasks/{id}/finish` for a coordination-only Task that was never claimed.
- `dispatched -> finished` (Worker HTTP finish report).
- Any non-terminal state (`held | queued | dispatched`) `-> cancelled`.
- `finished` and `cancelled` are terminal. **`cancelled` is never overwritten by a later finish report.**
- Progress, Deliverable, and Activity updates never change Task status. A pending-only snapshot records that the Harness reported. Step start and end come from the [Harness-authored steps](harness-integration.md#progress-steps). Even when every step is done, the Task stays `dispatched` until Finish or cancellation. Deliverable parts are owned by [Deliverables](deliverables.md).

### Archival

Archived is a lifecycle attribute, not a sixth status; the five `status` values never change.

- On the first transition into `finished` or `cancelled`, the Hub persists `terminalAtMs`. It is never derived from `updatedAtMs`, and `finishedAtMs` keeps its existing meaning (set only for `finished`).
- After the fixed [archive delay](storage.md#fixed-constants), the Hub maintenance sweep sets `archivedAtMs` once. Repeated sweeps keep the original stamp, and a Task without `terminalAtMs` (legacy data) is never archived.
- The Hub never physically deletes Task data through this lifecycle; the archive attribute is exposed through the ordinary Task read.
- A Worker may remove its own `worker/tasks/<taskId>/` runtime directory only after the fixed [Worker retention period](storage.md#fixed-constants) from the Hub's `archivedAtMs`, under the safety conditions in [Storage — Worker Task-directory retention](storage.md#worker-task-directory-retention).

## Task Definition

Client-supplied fields may be changed only by the pending edits above. `parentTaskId`, `sourceTaskId`, and `clientRef` are always immutable.

- **Relationships**: `parentTaskId`, `sourceTaskId`, `dependencies`.
- **Classification**: `spaceId` (stable identifier of an existing [Space](spaces.md), default `"general"`, retrieval/filter and Prompt scope), `tags` (unchanged, independent free-form labels).
- **Instruction**: `title`, `prompt`, optional `input`, `expectedOutput`, `externalReferences`, `metadata`.
- **Routing**: `requiredCapabilities` (each must name a Hub-listed capability, see [Authorization — Capability list](authorization.md#capability-list)) and Slot choice are **hard** constraints; `preferredWorkerId`, `preferredRole`, `preferredExecutorKind` are **soft** preferences the Hub never uses to block a claim.
- **Execution**: optional `preferredModel` (soft pass-through only; omitted when unset, and passed as the Harness's native model flag when that Harness supports one), optional `preferredSessionId` (best-effort native Session preference, not a routing constraint; see [Native Sessions](harness-integration.md#native-sessions)), optional `timeoutSeconds`, opaque `parameters`. A Worker's reported Executor `models` lists are advisory submitter choices; the Hub neither validates `preferredModel` against them nor uses it for routing.

Hub generates and owns: `id`, `rootTaskId`, `depth`, `status`, `ownerWorkerId`, `createdAtMs`, `updatedAtMs`, `finishedAtMs`, the lifecycle stamps `terminalAtMs` and `archivedAtMs`, the claim fields (`claimedWorkerId`, `slotId`, `executorKind`, `claimedAtMs`, `cancelState`, `cancelReason`), `blockedBy`, the latest Progress, the Task's one Deliverable, `activityCount`, the run record (`executorKind`, `model`, `sessionId`, `startedAtMs`, `endedAtMs`, `usage`), and derived subtree counts. The full Deliverable projection and its fields are owned by [Deliverables](deliverables.md). The Activity and run-record model is owned by [Harness integration — Activity capture](harness-integration.md#activity-capture). There is no Task `version`.

### Concurrency

Task mutations (submit, edit, cancel, coordination-only finish) accept an `Idempotency-Key`. Safety comes from the single SQLite writer checking preconditions (status, claim state) inside each transaction plus the unique claim; among authorized writers the last write wins. There is no optimistic version field and no ownership fence beyond Task ownership itself.

### Minimal Task Definition Example

```json
{
  "title": "Verify the build",
  "prompt": "Run the test suite and update the test steps in the Progress file."
}
```

## Task Bundle Import

- **Task Bundle Import**: A single atomic endpoint `POST /v1/task-bundles/import` submits up to 100 Tasks in one SQLite transaction, resolving bundle-local `clientRef` parent and sibling dependency references. The `task_` prefix is reserved for Hub-generated Task IDs; a bundle-local `clientRef` beginning with that prefix is rejected before persistence. Each Task is authorized with the same readiness rules: those whose prerequisites are all `finished` after the transaction become `queued` (and appear in `eligibleTaskIds`); the rest stay `held`. It never picks a Worker and never claims a Task. Every `spaceId` must reference an existing [Space](spaces.md).

## Business Retry

A business retry creates a new `held`/`queued` Task linked via `sourceTaskId` and submits it explicitly. Copying or retrying never cancels, replaces, or overwrites the source Task. A new Task starts a new native Session by default. An explicit preference follows the authorization, lookup and restore outcomes in [Native Sessions](harness-integration.md#native-sessions). Pause and Resume within a dispatched Task are not business retries.

## Coordination-only Parents

A Parent used purely to group work is never claimed. It stays `held` while its own declared dependencies are unfinished and can be closed with `POST /v1/tasks/{id}/finish` once that work is done; parentage alone never finishes a parent. This is the whole coordination model: there is no Planner, DAG engine, OR-join, or approval step.
