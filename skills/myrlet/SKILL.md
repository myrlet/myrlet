---
name: myrlet
description: Execute, submit, inspect, and coordinate Myrlet Hub Tasks through the flat headless Myrlet CLI, including the mandatory per-Task context read and Progress/Result/Deliverable reporting.
---

# Myrlet Tasks

Use the `myrlet` CLI (built on `myrlet-client`). Do not build another HTTP client, scheduler, or Worker loop. Every command is one English word with a typed target; a bare target is a Task ID. Myrlet is CLI-first: as the Owner Agent, you hold the user's ongoing conversation and decisions, delegate scoped work to remote Workers, and inspect results over `myrlet` (the Web UI is a read-only Task monitor and Admin console). A newly claimed Harness-backed Task always starts a fresh native Session; there is no cross-Task native Session restore. A dispatched Task can still be paused and resumed within its own live Session.

- Exact command syntax and exit behavior: [CLI reference](references/cli.md).
- Online background (not required for offline operation): [Architecture](https://github.com/myrlet/myrlet/blob/main/docs/architecture/README.md), [Task workflow](https://github.com/myrlet/myrlet/blob/main/docs/guides/tasks.md), and [Owner Agent integration](https://github.com/myrlet/myrlet/blob/main/docs/guides/agent-integration.md).

## Authenticate

```bash
export MYRLET_HUB_URL='http://127.0.0.1:4140'
export MYRLET_HOME='<data-root>'   # holds credentials.json (Admin) and worker/credentials.json
```

A Worker or Owner Agent uses its Worker's credential at `$MYRLET_HOME/worker/credentials.json` and inherits the Hub-assigned `worker` or `owner` tier; there is no separate Agent credential. Admin commands need a per-device Admin credential: obtain one with `myrlet login` (approve the printed request from an existing Admin, the Web UI, or on the Hub host with `myrlet approve device:<request-id> --local`). The Admin principal is separate and cannot impersonate Worker execution. Never place tokens in command arguments, committed files, Task prompts, or logs. Authority is owned by [Authorization — Principals and permission tiers](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#principals-and-permission-tiers).

## Start every Task with the context read

When you are the Harness executing a Task, your startup prompt names the Task ID. Before any work, run this once and read the complete output:

```bash
myrlet context '<task-id>'
```

It returns the `# Hub`, `# Space`, `# Worker`, and `# Task` Markdown sections in one call. The Hub, Space, and Worker sections are the three visible reusable instruction texts; the Task section contains the original assignment plus runtime facts and paths. It reads the local claim snapshot, so it works while the Hub is unreachable and never paginates. See [Scoped Prompts and Context — Context](https://github.com/myrlet/myrlet/blob/main/docs/architecture/context.md#context).

## Submit and inspect

Submission authorizes execution; there is no separate dispatch step. Readiness and `blockedBy` are owned by [Task model — Submission and readiness](https://github.com/myrlet/myrlet/blob/main/docs/architecture/task-model.md#submission-and-readiness).

```bash
myrlet --json submit \
  --idempotency-key issue-42-fix-1 \
  --title 'Fix issue 42' \
  --prompt 'Implement the requested fix and run verification'

myrlet --json submit --file task.json --idempotency-key issue-42-1
myrlet --json import --file bundle.json --idempotency-key issue-42-bundle-1

# Capture work now, release it later under the same Task ID
myrlet --json create task --space myrlet --title 'Center the empty canvas'
myrlet --json update '<task-id>' --prompt 'Center the empty state within the visible canvas'
myrlet --json trigger '<task-id>' --idempotency-key release-A

myrlet --json list tasks --status dispatched
myrlet --json show '<task-id>'
myrlet --json download '<task-id>' '<artifact-id>' --output ./report.pdf
myrlet --json tree '<task-id>'
myrlet --json eligibility '<task-id>'
myrlet --json activity '<task-id>'
myrlet --json list workers
myrlet --json show worker:<worker-id>
myrlet --json watch
```

`show worker:<worker-id>` lists the ordered Executors and each Harness's advisory model names. Choose one with `submit --preferred-model '<model>'`, or omit the flag for the Harness default; the Hub accepts any explicit string and never routes on it.

A draft is never claimed, woken, or counted as queued; only the explicit `trigger` releases it, applying the ordinary dependency-readiness rule to the existing Task ID. Add `--repeat` to `create task` when the trigger should also create one editable successor draft. Draft and repeat rules are owned by [Task model — Draft Capture, Trigger, and Repeat](https://github.com/myrlet/myrlet/blob/main/docs/architecture/task-model.md#draft-capture-trigger-and-repeat).

### Wait for selected Tasks without polling

Start one background watch per batch instead of repeatedly calling `show`:

```bash
myrlet --json watch '<task-a>' '<task-b>' --timeout 600
```

It stays silent while waiting and prints exactly one decision object when any named Task
reaches `finished` or `cancelled`, for example
`{"outcome":"terminal","terminal":[{"id":"task-a","status":"finished"}],"remaining":["task-b"]}`.
Review the terminal Tasks with `show`, then re-arm with only `remaining`. `--timeout`
bounds the whole wait and exits `8` with `outcome: "timeout"` and the outstanding IDs.
Statuses come from a fresh authoritative read, not from the event stream; unrelated
cluster events do not wake the wait, and `finished` is never a success verdict.

`show` includes `blockedBy`, the claim, latest Progress steps, the one `deliverable` object (Summary, Result Markdown, Artifact metadata, and Links), the run record, and `activityCount`. Activity item bodies are read separately with `activity`. Delivery outputs are registered explicitly with `attach` and `link`. Download a confirmed Artifact with `download`; it verifies the Hub-confirmed byte count and SHA-256 before publishing and never overwrites an existing file. Progress is an observation, not a countdown. The models are owned by [Harness integration — Activity capture](https://github.com/myrlet/myrlet/blob/main/docs/architecture/harness-integration.md#activity-capture) and [Deliverables](https://github.com/myrlet/myrlet/blob/main/docs/architecture/deliverables.md).

## Change pending work and cancel

While a Task is unclaimed you may change its fields or dependencies. Among authorized writers the last write wins; there is no version fence. See [Task model — Edits to an unclaimed Task](https://github.com/myrlet/myrlet/blob/main/docs/architecture/task-model.md#edits-to-an-unclaimed-task).

```bash
myrlet --json update '<task-id>' --depends-on '<other-id>'
myrlet --json update '<task-id>' --title 'New title'
myrlet --json update '<task-id>' --capability gpu --capability docker
myrlet --json update '<task-id>' --clear-capabilities
myrlet --json append '<task-id>' --message 'Skip e2e benchmarks; run unit tests only.'
myrlet --json append '<task-id>' --message 'Stop editing tests and revert test changes.' --steer
myrlet --json pause '<task-id>'
myrlet --json resume '<task-id>' --message 'Continue with the storage tests.'
myrlet --json control '<task-id>'
myrlet --json cancel '<task-id>'
myrlet --json finish '<task-id>'   # coordination-only Task that was never claimed
myrlet --json retry '<task-id>'    # new Task linked by sourceTaskId
```

- **Minor in-flight adjustment** (`dispatched` Harness Task): send one message with `append` (queued next-turn follow-up by default, or `--steer` where the Harness natively supports active-turn steering). Repeat an `uncertain` call with the same `--request-id`.
- **Same-Task Pause/Resume** (`dispatched` Harness Task): `pause` interrupts the active turn and the Task waits up to 30 minutes for `resume`; `resume` continues the same live Session with a new turn and an optional message; `control` reports the live state. Codex may keep tool children running during Pause. Pause/Resume never restores or reuses another Task's Session, and a new Harness-backed Task always starts fresh.
- **Major course change or multi-step continuation**: `cancel` the running Task if needed to free its Slot, read `show '<task-id>'` and `activity '<task-id>'` to preserve what was already discovered, align on the new plan with the user, and `submit --source-task-id '<task-id>'` a clean Task whose `--prompt` names the concrete findings, repository/branch coordinates, and next goal.

Cancelling a prerequisite does **not** release dependents; they stay `held` until edited or cancelled. Slot choice and `requiredCapabilities` are hard constraints; `preferredWorkerId`, `preferredRole`, and `preferredExecutorKind` are soft and never block a claim. Ownership authority is owned by [Authorization — Task ownership](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#task-ownership).

## Worker trust, Spaces, and Prompt administration

The Hub enables the `requireWorkerApproval` gate by default: a paired Worker is `pending` and claims nothing until an Admin approves it. The policy is owned by [Authorization — Worker trust and approval](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#worker-trust-and-approval).

```bash
myrlet --json approve worker:<worker-id>
myrlet --json update worker:<worker-id> --permission-tier owner --name 'Builder' --role coding
myrlet --json show policy
myrlet --json update policy --auto-approve true

myrlet --json list capabilities
myrlet --json create capability:gpu --description 'Host with an attached NVIDIA GPU'

myrlet --json list spaces
myrlet --json create space:release-1 --name 'Release 1'
myrlet --json list prompts
myrlet --json update prompt:hub --file prompts/myrlet.md
```

Space and Prompt models are owned by [Spaces](https://github.com/myrlet/myrlet/blob/main/docs/architecture/spaces.md) and [Scoped Prompts and Context](https://github.com/myrlet/myrlet/blob/main/docs/architecture/context.md). Each scope holds at most one Prompt; `update prompt:<scope> --file` creates or replaces it, and `delete prompt:<scope>` removes it. A fresh Hub seeds an editable Hub Prompt labeled **Myrlet default**; new Spaces and Workers start empty, and clearing a Prompt never triggers a hidden fallback or reseed. Capability names must come from the Hub list.

## Report from a Harness

Every execution-local command names its real Task ID and uses only `MYRLET_HOME`; it needs no Hub token. Start with one `context` read. The effective Hub Prompt then asks you to report truthful Progress immediately and whenever a step or estimate changes; a short Task may have one step. A Task ID from an old execution never affects a newer one on the same Slot.

```bash
myrlet context '<task-id>'                          # the mandatory one-call Context read
myrlet progress '<task-id>'                         # after each complete progress.json write
myrlet result '<task-id>'                           # reconcile the Hub Result copy now
myrlet result '<task-id>' --check                   # advisory feedback; never blocks
myrlet result '<task-id>' --status                  # compare local and Hub copies; never writes
myrlet attach '<task-id>' ./dist/report.pdf         # register one Artifact
myrlet link '<task-id>' https://example.com/report  # register one external Link
myrlet done '<task-id>'                             # signals work finished; requests Result reconciliation
```

The reply separates local receipt from Hub confirmation; a local receipt alone does not confirm Hub storage. `done` is optional and repeatable: Worker-observed end of the Harness process group still triggers the final sync and Finish. Because follow-up Tasks start fresh Sessions, record concrete file paths, commit/branch coordinates, and conclusions in `result.md` and register generated patches or outputs with `attach`. The Worker captures your structured stdout as Activity on a best-effort basis; a Summary never replaces the Result. A missing Progress report is only an observation: never fabricate one, and never infer failure from its absence.

## Interpret status honestly

Read the current status from `show`. The six states and their legal transitions are owned by [Task model — Lifecycle](https://github.com/myrlet/myrlet/blob/main/docs/architecture/task-model.md#lifecycle). A `draft` is captured but not authorized to run. `finished` is not a success or failure verdict, and `cancelled` is terminal but not proof that a remote process or side effect stopped.

## Retry safely

- Repeat a lost request with the **same `--idempotency-key`** and unchanged payload.
- Never assume a disconnected Worker stopped executing. A business retry creates a **new** Task linked via `sourceTaskId`.
