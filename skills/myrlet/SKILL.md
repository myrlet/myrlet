---
name: myrlet
description: Submit, inspect, claim, and monitor Myrlet Hub Tasks, and report done or read results through the headless Myrlet CLI.
---

# Myrlet Tasks

Use the `myrlet` CLI (built on `myrlet-client`). Do not build another HTTP client, scheduler, or Worker loop.
For a local Hub and Worker first, see the [Developer Quickstart](../../docs/guides/getting-started.md). See [references/cli.md](references/cli.md) for exact command syntax and [docs/architecture/README.md](../../docs/architecture/README.md) for the canonical V1 contract.

> Pre-release: commands follow the [#41 contract](https://github.com/myrlet/myrlet/issues/41); parts of it are still being implemented.

## Authenticate

```bash
export MYRLET_HUB_URL='http://127.0.0.1:4140'
export MYRLET_ADMIN_TOKEN='<hub-admin-token>'   # Admin only
```

A Worker or Owner Agent uses its Worker's credential at `$MYRLET_HOME/worker/credentials.json`
(set `MYRLET_HOME`) and inherits the Hub-assigned `worker` or `owner` tier; there is no separate
Agent credential. Tier authority is owned by [Authorization — Principals and permission tiers](../../docs/architecture/authorization.md#principals-and-permission-tiers); the Admin token is a separate principal for
Worker administration and cannot impersonate Worker execution. Never place tokens in command
arguments, committed files, Task prompts, or logs.

## Submit and Inspect

Submission authorizes execution; readiness and `blockedBy` behavior are owned by [Task model — Submission and readiness](../../docs/architecture/task-model.md#submission-and-readiness). You never dispatch.

```bash
# Submit one Task (authorizes it)
myrlet --json tasks submit \
  --idempotency-key issue-42-fix-1 \
  --title 'Fix issue 42' \
  --prompt 'Implement the requested fix and run verification'

# Or submit a full TaskDefinition JSON file
myrlet --json tasks submit --file task.json --idempotency-key issue-42-1

# Or atomically submit a Bundle (up to 100 Tasks, local clientRef references)
myrlet --json tasks import --file bundle.json --idempotency-key issue-42-bundle-1

# Inspect Tasks, trees, blockers, Workers, and events (Owner or Admin; Worker for its own Task)
myrlet --json tasks list
myrlet --json tasks show '<task-id>'
myrlet --json tasks tree '<task-id>'
myrlet --json workers list
myrlet --json workers show '<worker-id>'
myrlet --json events watch
```

`tasks show` includes `blockedBy` (the dependencies keeping a Task `held`), the claim, the latest Progress steps, the latest result Markdown, the `harnessSummary`, the `run` record, and `activityCount`. The steps keep their own status (`pending`, `running`, `blocked`, `done`, `skipped`), index order, their required `estimateMin`, and actual times. Task lists and the Snapshot carry only `progressSummary` (`resolvedSteps`, `totalSteps`, and a floor `percentage`); there is no whole-Task estimate or countdown. Activity item bodies are read separately with `GET /v1/tasks/{id}/activity?after=<seq>&limit=<n>` for the Task you claimed or, as Owner/Admin, any Task. Activity is the ordered timeline of the Harness's own output (`prompt`, `message`, `toolCall`); its model is owned by [Harness integration — Activity capture](../../docs/architecture/harness-integration.md#activity-capture).

## Task Ownership

Ownership authority is owned by [Authorization — Task ownership](../../docs/architecture/authorization.md#task-ownership): an owner-tier Worker may manage a Task only if it is the effective owner of that Task or of an ancestor. A Task submitted with a Worker credential is owned by that Worker; an Admin-submitted Task has no owner.

An owner-tier Worker takes ownership with `POST /v1/tasks/{id}/owner` (via the Hub HTTP API); the transfer emits `task.owner_changed`. The Worker executing a Task gains no authority from its claim: it executes and does not decompose.

## Worker Trust

The Hub enables the **Worker approval** gate by default: `requireWorkerApproval`. A freshly paired Worker is `pending` and claims nothing until an Admin approves it. The approval rules are owned by [Authorization — Worker trust and approval](../../docs/architecture/authorization.md#worker-trust-and-approval).

```bash
myrlet --json workers list                              # tier, approval, scheduling inventory
myrlet --json workers show '<worker-id>'                # same detail for one Worker (Owner or Admin)
myrlet --json workers approve '<worker-id>'
myrlet --json workers update '<worker-id>' --permission-tier owner --name 'Builder' --role coding   # Admin; promote, demote, or relabel
```

A Worker can never change its own tier; only an Admin can promote it to `owner` or demote it back, and `workers update` sets any present attribute (permission tier, display `name`, `roles`). The Hub schedules against the latest inventory the Worker reports, so there is no configuration-approval step. A scheduling change to `worker.yaml` reconnects the Worker, its new inventory is recorded before `hub.welcome`, and it applies immediately (see [Worker protocol — Scheduling-change reload](../../docs/architecture/worker-protocol.md#scheduling-change-reload)).

To automate approval for a trusted fleet, an Admin may change the Hub policy; it only affects later decisions:

```bash
myrlet --json policy show
myrlet --json policy set --auto-approve true     # approve every later Pair
```

Tasks may require capabilities by name, and names must come from the Hub's Admin-managed list (owned by [Authorization — Capability list](../../docs/architecture/authorization.md#capability-list)):

```bash
myrlet --json capabilities list
myrlet --json capabilities add gpu --description 'Host with an attached NVIDIA GPU'
myrlet --json capabilities remove gpu
```

## Change Pending Work and Cancel

While a Task is unclaimed you may change any of its fields or dependencies; the Hub recomputes `held`/`queued`. Among authorized writers the last write wins; there is no version fence (see [Task model — Edits to an unclaimed Task](../../docs/architecture/task-model.md#edits-to-an-unclaimed-task)).

```bash
myrlet --json tasks update '<task-id>' --depends-on '<other-id>'
myrlet --json tasks update '<task-id>' --title 'New title'
myrlet --json tasks update '<task-id>' --capability gpu --capability docker  # replace requiredCapabilities
myrlet --json tasks update '<task-id>' --clear-capabilities                   # empty requiredCapabilities
myrlet --json tasks update '<task-id>' --preferred-role builder               # set a soft preference
myrlet --json tasks update '<task-id>' --clear-preferred-worker               # clear a soft preference
myrlet --json tasks cancel '<task-id>'
myrlet --json tasks finish '<task-id>'   # coordination-only Task that was never claimed
```

Routing edits send only the flags you pass: an omitted preference or capability list stays unchanged, a `--preferred-*` value sets it, and its `--clear-preferred-*` flag sends `null`. `requiredCapabilities` and Slot choice are hard constraints; `preferredWorkerId`, `preferredRole`, and `preferredExecutorKind` are soft and never block a claim (see [Task model — Task Definition](../../docs/architecture/task-model.md#task-definition)).

Cancelling a prerequisite does **not** change its dependents: they stay `held` until you edit their dependencies or cancel them (see [Task model — Submission and readiness](../../docs/architecture/task-model.md#submission-and-readiness)).

## Report from a Harness

Every execution-local command names its real Task ID (from the startup prompt) and uses only `MYRLET_HOME`; it needs no Hub token. A Task ID from an old execution never affects a newer one on the same Slot (see [Worker protocol — Worker local state, control socket, and shutdown](../../docs/architecture/worker-protocol.md#worker-local-state-control-socket-and-shutdown)).

```bash
myrlet --json context show '<task-id>' # bounded claim-captured prompt/skill index
myrlet --json context prompts read '<task-id>' # effective prompt texts in order
myrlet --json context skills read '<task-id>' '<name>' [path] # one skill file
myrlet progress sync '<task-id>'     # after each complete progress.json write
myrlet done '<task-id>'              # last command before exit; requests sync and finish
myrlet result check '<task-id>'      # advisory Markdown feedback; warnings never block
myrlet result sync '<task-id>'       # reconcile the Hub copy now
myrlet result status '<task-id>'     # compare local and Hub copies; never writes
```

The reply separates local receipt from Hub confirmation. `progress sync` never requests Finish, and a local receipt alone does not confirm Hub storage: a valid report awaiting delivery is pending and unconfirmed, and an invalid file is rejected with no Hub write. `done` is optional and repeatable: Worker-observed end of the Harness process group still triggers the final sync and Finish. The Worker captures your own structured stdout as an Activity timeline and a Summary on a best-effort basis; a Summary never replaces the Result (see [Harness integration — Activity capture](../../docs/architecture/harness-integration.md#activity-capture)).

## Interpret Task Status Honestly

- `held`: submitted, but a named prerequisite is not `finished`.
- `queued`: authorized and ready; waiting for an eligible Worker to claim it.
- `dispatched`: a Worker claimed the Task; the Task records its `claimedWorkerId` and `slotId`. Read the latest [Harness-authored steps](../../docs/architecture/harness-integration.md#progress-steps) for progress and step timing.
- `finished`: the claiming Worker reported handling ended. **Not a success or failure verdict.**
- `cancelled`: explicitly cancelled. Terminal (`finished` never overwrites `cancelled`), and **not** proof that a remote process or side effect stopped.

The five states and their transitions are owned by [Task model — Lifecycle](../../docs/architecture/task-model.md#lifecycle).

## Retry Safely

- Repeat a lost request with the **same `--idempotency-key`** and unchanged payload.
- Never assume a disconnected Worker stopped executing. A business retry creates a **new** Task linked via `sourceTaskId` and submits it explicitly.
