# Task Model

A **Task** is the durable unit of work owned by Hub, and the single identity of a Hub-to-Worker handoff. A Subtask is an ordinary Task with `parentTaskId` set.
A Task is claimed at most once; the claim records the executing Worker and Slot on the Task itself. `preferredWorkerId` is a soft routing preference and never grants assignment, execution authority, or read visibility.
Harness Sessions and Workspaces are private to the Harness and are not Task fields or Myrlet identities.

## Task Tree and Dependencies

- A Task Tree has at most **5 levels** including the Root (`depth` 1..=5).
- A Root has `parentTaskId: null` and `rootTaskId == taskId`. `parentTaskId` is immutable.
- No self-parenting and no parent cycles.
- **Sibling dependencies only**: `dependencies` may reference only Tasks with the same `parentTaskId` (Roots may depend on other Roots). Cycles are rejected, both at submission and when dependencies are edited.
- Dependency satisfaction is a deterministic readiness check, not a DAG workflow engine: a declared dependency is satisfied **only** when its status is `finished`.
- **Parent vs. subtree**: Creating Subtasks does not finish a Parent. A claimed Parent ends via its Worker's `finished` report; a coordination-only Parent that was never claimed may be explicitly marked `finished` via `POST /v1/tasks/{id}/finish` (never fabricating a Worker report). Subtree counts are derived views and never change the Parent's status.

## Ownership

- **Owner identity**: a Task's owner is an owner-tier **Worker** (`ownerWorkerId`). All Agents on that Worker share it; there is no per-Agent identity. A Task submitted with a Worker credential is owned by that Worker. A Task submitted by the Admin has no owner (Admin-owned).
- **Authority inherits down the tree**: Worker W may manage Task T iff W owns T or owns any ancestor of T. Managing covers creating a child under T, editing T, cancelling T, and coordination-finishing T.
- Any owner-tier Worker may create a Root Task. A Bundle imported under an existing parent requires authority on that parent; imported Tasks are owned by the importer.
- **Takeover**: any owner-tier Worker may become owner of a Task via `POST /v1/tasks/{id}/owner`, which emits `task.owner_changed`. The Admin may perform every action.
- **Executing Worker**: the Worker executing a Task gains no authority from its claim. Tasks arrive already planned, so it executes and does not decompose.
- **Lost owner**: if the owner Worker is revoked or demoted, the owner record is kept but its writes are rejected; another owner-tier Worker takes over, or the Admin acts.

## Submission and Readiness

There is **no separate dispatch step**: `submit` authorizes a Task for execution, and `import` authorizes an atomic batch with the same rules.

| Submitted status | Condition | What the caller observes |
| --- | --- | --- |
| `queued` | Every declared dependency is already `finished` (or there are none). | The Task waits for an eligible Worker to claim it. It is claimable immediately. |
| `held` | At least one declared dependency has any other status, including `cancelled`. | The Task names its blocking dependency IDs and statuses in `blockedBy`. |

- A `finished` prerequisite releases its waiting siblings; a `cancelled` prerequisite **keeps them `held`**.
- Only an explicit authorized action changes a dependency or cancels a dependent. Cancellation never edits the graph or cascades on its own.
- `submit` and `import` are idempotent under `Idempotency-Key`; replay returns the originally committed Task(s).

### Edits to an unclaimed Task

While a Task is `held` or `queued` (unclaimed), any `TaskDefinition` field or `dependencies` may be edited (`POST /v1/tasks/{id}`) by a principal with authority on the Task. The Hub revalidates sibling rules, rejects cycles, recomputes `held` ⇄ `queued`, and reissues wakeups. There is no version fence: the single SQLite writer checks the Task is still unclaimed inside the transaction, and among authorized writers the last write wins. An edit that races a claim fails with `409 InvalidTransition`, so a claimed Task keeps the execution context it was claimed with.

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
- Progress, Result, and activity updates never change Task status. Execution start is derived from the Task's Progress `firstAcceptedAtMs`; if no Progress ever arrives, the Task stays `dispatched` until `finished` or `cancelled`.

## Task Definition

Client-supplied fields are immutable after submission, except the pending edits above:

- **Relationships**: `parentTaskId`, `sourceTaskId`, `dependencies`.
- **Classification**: `category` (free ASCII token up to 64 chars, default `"general"`, retrieval/filter only), `tags`.
- **Instruction**: `title`, `prompt`, optional `input`, `expectedOutput`, `externalReferences`, `metadata`.
- **Routing**: `requiredCapabilities` and Slot choice are **hard** constraints; `preferredWorkerId`, `preferredRole`, `preferredExecutorId` are **soft** preferences the Hub never uses to block a claim.
- **Execution**: optional `preferredModel` (soft pass-through only; omitted if Harness lacks a native flag), optional `timeoutSeconds`, opaque `parameters`.

Hub generates and owns: `id`, `rootTaskId`, `depth`, `status`, `ownerWorkerId`, `createdAtMs`, `updatedAtMs`, `finishedAtMs`, the claim fields (`claimedWorkerId`, `slotId`, `executorId`, `claimedAtMs`, `cancelState`, `cancelReason`), `blockedBy`, the latest Progress and Result (`resultMarkdown`, `resultSha256`, `resultRecordedAtMs`), the activity `harnessSummary` and `toolCallCount`, and derived subtree counts. There is no Task `version`.

### Concurrency

Task mutations (submit, edit, cancel, coordination-only finish) accept an `Idempotency-Key`. Safety comes from the single SQLite writer checking preconditions (status, claim state) inside each transaction plus the unique claim; among authorized writers the last write wins. There is no optimistic version field and no ownership fence beyond Task ownership itself.

### Minimal Task Definition Example

```json
{
  "title": "Verify the build",
  "prompt": "Run the test suite and write a brief summary to the Progress file."
}
```

## Task Bundle Import

- **Task Bundle Import**: A single atomic endpoint `POST /v1/task-bundles/import` submits up to 100 Tasks in one SQLite transaction, resolving bundle-local `clientRef` parent and sibling dependency references. Each Task is authorized with the same readiness rules: those whose prerequisites are all `finished` after the transaction become `queued` (and appear in `eligibleTaskIds`); the rest stay `held`. It never picks a Worker and never claims a Task.

## Business Retry

A business retry creates a new `held`/`queued` Task linked via `sourceTaskId` and submits it explicitly. Copying or retrying never cancels, replaces, or overwrites the source Task.

## Coordination-only Parents

A Parent used purely to group work is never claimed. It stays `held` while its own declared dependencies are unfinished and can be closed with `POST /v1/tasks/{id}/finish` once that work is done; parentage alone never finishes a parent. This is the whole coordination model: there is no Planner, DAG engine, OR-join, or approval step.
