---
name: myrlet
description: Execute, submit, inspect, and coordinate Myrlet Hub Tasks through the flat headless Myrlet CLI, including the mandatory per-Task context read and Progress/Result/Deliverable reporting.
---

# Myrlet Tasks

Use the `myrlet` CLI (built on `client`). Do not build another HTTP client, scheduler, or
Worker loop. Every command is one English word with a typed target; a bare target is a Task
ID. As the Owner Agent you hold the user's ongoing conversation and decisions; the Web UI is a
read-only Task monitor and Admin console. A newly claimed Harness-backed Task always starts a
fresh native Session; a dispatched Task accepts one live `append` message.

Exact syntax, flags, and exit behavior: [CLI reference](references/cli.md). Background (not
required for offline use): [Architecture](https://github.com/myrlet/myrlet/blob/main/docs/architecture/README.md#core-invariants)
and the [Owner Agent guide](https://github.com/myrlet/myrlet/blob/main/docs/guides/agent-integration.md).

## Authenticate

```bash
export MYRLET_HUB_URL='http://127.0.0.1:4140'
export MYRLET_HOME='<data-root>'   # credentials.json (Admin) and worker/credentials.json
```

A Worker or Owner Agent uses its Worker credential at `$MYRLET_HOME/worker/credentials.json`
and inherits the Hub-assigned `worker` or `owner` tier; there is no separate Agent credential.
Admin commands need a per-device Admin credential from `myrlet login`, approved by an existing
Admin, the Web UI, or on the Hub host with `myrlet approve device:<request-id> --local`. Never
place tokens in arguments, committed files, Task prompts, or logs.

## Start every Task with the context read

When you are the Harness executing a Task, your startup prompt names the Task ID. Before any
work, run this once and read the complete output:

```bash
myrlet context '<task-id>'
```

It returns the `# Hub`, `# Space`, `# Worker`, and `# Task` sections in one call: the three
reusable instruction texts plus the assignment and runtime paths. It reads the local claim
snapshot, so it works while the Hub is unreachable and never paginates.

## Report to the operator

Use your Worker credential to send verified facts or ask for human input. Attach only Task
references and findings you are authorized to share. Ordinary Workers must reference a Task
they claimed. An Owner may omit `--task-id`.

```bash
myrlet --json create message --task-id '<task-id>' --message 'Review is blocked on access.' --idempotency-key '<unique-key>'
myrlet --json append 'message:<id>' --message ' Access was restored.' --idempotency-key '<another-key>'
```

Keep the same key and body when retrying an uncertain write. A read marker conveys no
approval. Return to watching unaffected work and follow the user's escalation rules.

## Submit and inspect

Submission authorizes execution; there is no separate dispatch step. Readiness and `blockedBy`
are owned by [Task model — Submission and readiness](https://github.com/myrlet/myrlet/blob/main/docs/architecture/task-model.md#submission-and-readiness).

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
myrlet --json tree '<task-id>'
myrlet --json eligibility '<task-id>'
myrlet --json activity '<task-id>'
myrlet --json show worker:<worker-id>
```

A draft keeps its ID when released manually or on schedule. Only its direct effective Owner
can arm a complete draft with `--trigger-at-ms`. Use `--repeat --repeat-every-seconds <n>`
for fixed intervals. Runs can overlap. Cancel the remaining draft to stop future releases. `show` includes `blockedBy`, the claim, latest Progress, the one `deliverable`
object, the run record (an absent `endOutcome` means unknown), and `activityCount`. Download a
confirmed Artifact with `download`; it verifies the confirmed byte count and SHA-256 and never
overwrites an existing file. Progress is an observation, not a countdown, and `finished` is
never a success verdict. Delivery outputs are registered with `attach` and `link`.

### Watch as a background Owner

Keep the goal, permitted actions, deadline, Task IDs and request IDs in your own session.
On startup and after reconnect, refresh `list workers` and `show` for tracked Tasks.
Global `myrlet --json watch` prints a fresh Snapshot on each connection. Use event lines
as hints to read again. Missed events are never replayed.

```bash
myrlet --json watch '<task-a>' '<task-b>' --timeout 600
```

A targeted wait prints one decision when any named Task is terminal. Inspect each entry in
`terminal` with `show` and re-arm only for nonempty `remaining`. Exit `8` means timeout.
Recheck current state and your deadline before waiting again.

A `manual` execution can stay `dispatched` and hold its Slot after a turn. Heartbeat samples
do not wake either watch. Check the optional top-level `executionState` with
`myrlet --json show '<task-id>'` periodically, for example every 10 seconds. Missing means unknown. At `idle`,
review the latest Activity and Deliverable before an authorized `append` or `close`. Wait for
new evidence before acting again because an idle sample can outlast the turn it describes.
For independent follow-ups, use `submit --source-task-id` with a stable idempotency key and
track the new ID. Report blockers and uncertain outcomes to the user within the agreed scope.

## Change pending work and cancel

While a Task is unclaimed you may change its fields or dependencies; `update` sends only the
fields you name and the Hub merges them. Among authorized writers the last write wins. See [Task model — Edits to an unclaimed Task](https://github.com/myrlet/myrlet/blob/main/docs/architecture/task-model.md#edits-to-an-unclaimed-task).

```bash
myrlet --json update '<task-id>' --depends-on '<other-id>'
myrlet --json update '<task-id>' --capability gpu --capability docker
myrlet --json append '<task-id>' --message 'Skip e2e benchmarks; run unit tests only.'
myrlet --json append '<task-id>' --message 'Stop editing tests and revert them.' --steer
myrlet --json cancel '<task-id>'
myrlet --json submit --file group.json   # {"kind":"coordination","title":"Verify"}
myrlet --json retry '<task-id>'    # new Task linked by sourceTaskId
```

- **Minor in-flight adjustment** (`dispatched` Task): send one message with `append` (next-turn
  follow-up by default, or `--steer` where the Harness supports active-turn steering).
  During an active turn only Pi supports native follow-up. Claude and Codex require settled manual idle for the next prompt.
  Repeat an `uncertain` call with the same `--request-id`. A Task either keeps running or is
  cancelled; never synthesize a pause/resume loop.
- **Major course change or continuation**: `cancel` the running Task if needed, read
  `show '<task-id>'` and `activity '<task-id>'` to preserve what was discovered, and
  `submit --source-task-id '<task-id>'` a clean Task naming concrete findings, repository/branch
  coordinates, and the next goal.

Cancelling a prerequisite does **not** release dependents. Slot choice and
`requiredCapabilities` are hard constraints; `preferredWorkerId`, `preferredRole`, and
`preferredExecutorKind` are soft and never block a claim.

## Administration

The Hub enables `requireWorkerApproval` by default: a paired Worker is `pending` until an Admin
approves it ([Worker trust](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#worker-trust-and-approval)).

```bash
myrlet --json approve worker:<worker-id>
myrlet --json update worker:<worker-id> --permission-tier owner --name 'Builder' --role coding
myrlet --json list capabilities
myrlet --json list spaces
myrlet --json update prompt:hub --file prompts/myrlet.md
```

Each scope holds at most one Prompt; `update prompt:<scope> --file` creates or replaces it and
`delete prompt:<scope>` removes it. A fresh Hub seeds an editable Hub Prompt labeled **Myrlet
default**; new Spaces and Workers start empty, and clearing a Prompt never triggers a hidden
fallback. Capability names must come from the Hub list.

## Report from a Harness

Every execution-local command names its real Task ID and uses only `MYRLET_HOME`; it needs no
Hub token. Start with one `context` read. The effective Hub Prompt asks for truthful Progress
immediately and whenever a step or estimate changes; a short Task may have one step.

```bash
myrlet context '<task-id>'                          # the mandatory one-call Context read
myrlet progress '<task-id>'                         # after each complete progress.json write
myrlet result '<task-id>'                           # reconcile the Hub Result copy now
myrlet result '<task-id>' --check                   # advisory feedback; never blocks
myrlet result '<task-id>' --status                  # compare local and Hub copies; never writes
myrlet attach '<task-id>' ./dist/report.pdf         # register one Artifact
myrlet link '<task-id>' https://example.com/report  # register one external Link
myrlet done '<task-id>'                             # requests Result reconciliation
```

The reply separates local receipt from Hub confirmation; a local receipt alone does not confirm
Hub storage. `done` is optional and repeatable: Worker-observed end of the Harness process group
still triggers the final sync and Finish. Because follow-up Tasks start fresh Sessions, record
concrete file paths, commit/branch coordinates, and conclusions in `result.md` and register
generated outputs with `attach`. A missing Progress report is only an observation: never
fabricate one, and never infer failure from its absence.

For additional instructions within the same execution, keep one cumulative Task Progress: read existing steps, preserve stable indices and completed timestamps, revise unfinished steps as needed, and append steps only for additional work. Never reset or split Progress by message or turn; it is not a lifecycle input.

## Interpret status and retry honestly

Read the current status from `show`, together with `kind`. The six execution states and legal
transitions are owned by [Task model — Lifecycle](https://github.com/myrlet/myrlet/blob/main/docs/architecture/task-model.md#lifecycle);
a coordination group only displays `pending`, `active`, or `finished`, derived from its children.
A `draft` is captured but not authorized to run. `finished` is not a success or failure verdict,
and `cancelled` is terminal but not proof that a remote process or side effect stopped.

- Repeat a lost request with the **same `--idempotency-key`** and unchanged payload.
- Never assume a disconnected Worker stopped executing. A business retry creates a **new** Task
  linked via `sourceTaskId`.
