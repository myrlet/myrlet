---
name: myrlet
description: Submit, inspect, claim, and monitor Myrlet Hub Tasks, and report done or read results through the headless Myrlet CLI.
---

# Myrlet Tasks

Use the `myrlet` CLI (built on `myrlet-client`). Do not build another HTTP client, scheduler, or Worker loop.

- Exact command syntax and exit behavior: [CLI reference](references/cli.md).
- Online background (not required for offline operation): [Architecture](https://github.com/myrlet/myrlet/blob/main/docs/architecture/README.md), [Task workflow](https://github.com/myrlet/myrlet/blob/main/docs/guides/tasks.md), and [Owner Agent integration](https://github.com/myrlet/myrlet/blob/main/docs/guides/agent-integration.md).

## Authenticate

```bash
export MYRLET_HUB_URL='http://127.0.0.1:4140'
export MYRLET_HOME='<data-root>'   # holds credentials.json (Admin) and worker/credentials.json
```

A Worker or Owner Agent uses its Worker's credential at `$MYRLET_HOME/worker/credentials.json` and inherits the Hub-assigned `worker` or `owner` tier; there is no separate Agent credential. Admin commands need a per-device Admin credential: obtain one with `myrlet auth login` (approve the printed request from an existing Admin, the Web UI, or on the Hub host with `myrlet auth local devices approve <request-id>`). The Admin principal is separate and cannot impersonate Worker execution. Never place tokens in command arguments, committed files, Task prompts, or logs. Authority is owned by [Authorization — Principals and permission tiers](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#principals-and-permission-tiers).

## Submit and inspect

Submission authorizes execution; there is no separate dispatch step. Readiness and `blockedBy` are owned by [Task model — Submission and readiness](https://github.com/myrlet/myrlet/blob/main/docs/architecture/task-model.md#submission-and-readiness).

```bash
myrlet --json tasks submit \
  --idempotency-key issue-42-fix-1 \
  --title 'Fix issue 42' \
  --prompt 'Implement the requested fix and run verification'

myrlet --json tasks submit --file task.json --idempotency-key issue-42-1
myrlet --json tasks import --file bundle.json --idempotency-key issue-42-bundle-1

myrlet --json tasks list
myrlet --json tasks show '<task-id>'
myrlet --json tasks tree '<task-id>'
myrlet --json tasks eligibility '<task-id>'
myrlet --json tasks activity '<task-id>'
myrlet --json workers list
myrlet --json workers show '<worker-id>'
myrlet --json events watch
```

`workers show` lists the ordered Executors and each Harness's advisory model names. Choose one with `tasks submit --preferred-model '<model>'`, or omit the flag for the Harness default; the Hub accepts any explicit string and never routes on it.

`tasks show` includes `blockedBy`, the claim, latest Progress steps, the one `deliverable` object (Summary, Result Markdown, Artifact metadata, and Links), the run record, and `activityCount`. Activity item bodies are read separately with `tasks activity`. Delivery outputs are registered explicitly with `deliverable artifact add` and `deliverable link add`. Progress is an observation, not a countdown. The models are owned by [Harness integration — Activity capture](https://github.com/myrlet/myrlet/blob/main/docs/architecture/harness-integration.md#activity-capture) and [Deliverables](https://github.com/myrlet/myrlet/blob/main/docs/architecture/deliverables.md).

## Change pending work and cancel

While a Task is unclaimed you may change its fields or dependencies. Among authorized writers the last write wins; there is no version fence. See [Task model — Edits to an unclaimed Task](https://github.com/myrlet/myrlet/blob/main/docs/architecture/task-model.md#edits-to-an-unclaimed-task).

```bash
myrlet --json tasks update '<task-id>' --depends-on '<other-id>'
myrlet --json tasks update '<task-id>' --title 'New title'
myrlet --json tasks update '<task-id>' --capability gpu --capability docker
myrlet --json tasks update '<task-id>' --clear-capabilities
myrlet --json tasks cancel '<task-id>'
myrlet --json tasks finish '<task-id>'   # coordination-only Task that was never claimed
myrlet --json tasks retry '<task-id>'    # new Task linked by sourceTaskId
```

Cancelling a prerequisite does **not** release dependents; they stay `held` until edited or cancelled. Slot choice and `requiredCapabilities` are hard constraints; `preferredWorkerId`, `preferredRole`, and `preferredExecutorKind` are soft and never block a claim. Ownership authority is owned by [Authorization — Task ownership](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#task-ownership).

## Worker trust and catalog administration

The Hub enables the `requireWorkerApproval` gate by default: a paired Worker is `pending` and claims nothing until an Admin approves it. The policy is owned by [Authorization — Worker trust and approval](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#worker-trust-and-approval).

```bash
myrlet --json workers approve '<worker-id>'
myrlet --json workers update '<worker-id>' --permission-tier owner --name 'Builder' --role coding
myrlet --json policy show
myrlet --json policy set --auto-approve true

myrlet --json capabilities list
myrlet --json capabilities add gpu --description 'Host with an attached NVIDIA GPU'

myrlet --json workspaces list
myrlet --json prompts list
myrlet --json skills list
myrlet --json bindings show workspace:release-1
```

Catalog and binding models are owned by [Prompt and Skill Context](https://github.com/myrlet/myrlet/blob/main/docs/architecture/context.md) and [Workspaces](https://github.com/myrlet/myrlet/blob/main/docs/architecture/workspaces.md). Capability names must come from the Hub list.

## Report from a Harness

Every execution-local command names its real Task ID (from the startup prompt) and uses only `MYRLET_HOME`; it needs no Hub token. A Task ID from an old execution never affects a newer one on the same Slot.

```bash
myrlet context show '<task-id>'                     # bounded claim-captured prompt/skill index
myrlet context prompts read '<task-id>'             # effective prompt texts in order
myrlet context skills read '<task-id>' '<name>' [path]
myrlet progress sync '<task-id>'                    # after each complete progress.json write
myrlet done '<task-id>'                             # last command before exit
myrlet result check '<task-id>'                     # advisory feedback; never blocks
myrlet result sync '<task-id>'                      # reconcile the Hub copy now
myrlet result status '<task-id>'                    # compare local and Hub copies; never writes
```

The reply separates local receipt from Hub confirmation; a local receipt alone does not confirm Hub storage. `done` is optional and repeatable: Worker-observed end of the Harness process group still triggers the final sync and Finish. The Worker captures your structured stdout as Activity on a best-effort basis; a Summary never replaces the Result.

## Interpret status honestly

Read the current status from `tasks show`. The five states and their legal transitions are owned by [Task model — Lifecycle](https://github.com/myrlet/myrlet/blob/main/docs/architecture/task-model.md#lifecycle). `finished` is not a success or failure verdict, and `cancelled` is terminal but not proof that a remote process or side effect stopped.

## Retry safely

- Repeat a lost request with the **same `--idempotency-key`** and unchanged payload.
- Never assume a disconnected Worker stopped executing. A business retry creates a **new** Task linked via `sourceTaskId`.
