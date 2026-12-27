---
name: myrlet
description: Execute, submit, inspect, and coordinate Myrlet Hub Tasks, recover Task context, post Space Chat updates, report Progress and Results, and hand off Deliverables through the Myrlet CLI.
---

# Myrlet Tasks

Use the `myrlet` CLI (built on `client`). Do not build another HTTP client, scheduler, or
Worker loop. Every command is one English word with a typed target; a bare target is a Task
ID. As the Owner Agent you hold the user's ongoing conversation and decisions; the Web UI is a
read-only Task monitor and Admin console. A newly claimed Harness-backed Task always starts a
fresh native Session. A Task is the unit of work; each Round is one contiguous interaction,
and a live `idle`/`running` Task accepts a live `append`.

Exact syntax, flags, and exit behavior: [CLI reference](references/cli.md). Background (not
required for offline use): [Architecture](https://github.com/myrlet/myrlet/blob/main/docs/architecture/README.md#core-invariants)
and the [Owner Agent guide](https://github.com/myrlet/myrlet/blob/main/docs/guides/agent-integration.md).

## Authenticate

```bash
export MYRLET_HUB_URL='http://127.0.0.1:4140'
export MYRLET_HOME='<data-root>'   # choose a trusted operator home OR the Worker home
```

For external coordination, ask Admin for `myrlet create credential --tier owner` and
paste the complete issued token into `myrlet login --hub-url "$MYRLET_HUB_URL"` on the
operator host. Use `readonly` for global observation, not administration. Only Admin can
manage policy, Workers or credentials. Never place tokens in arguments, files in Git,
Task prompts or logs.

A managed Harness inherits the launching Worker's `worker` or `owner` tier via
`MYRLET_CREDENTIAL_MODE=worker` and the bound `worker/credentials.json`. API owners
can coordinate but cannot claim, report execution or send Task-originated messages.
Use `myrlet whoami` to check the selected identity before acting.

## Start every Task with the context read

When you are the Harness executing a Task, your startup prompt names the Task ID. Before any
work, run this once and read the complete output:

```bash
myrlet context '<task-id>'
```

It returns the `# Hub`, `# Space`, `# Worker`, and `# Task` sections in one call: the three
reusable instruction texts plus the assignment and runtime paths. It reads the local claim
snapshot, so it works while the Hub is unreachable and never paginates.

On a new instruction or after context loss, read it again for current Round paths. Recover
the latest authorized changes from the conversation and Task Result. The captured Prompts
stay fixed for this claim. Check the current Round's Progress and verify any previous handoff
before repeating it.

## Coordinate in a Space

As Owner or Admin, read the Space's `doc:space:<id>:memory` and `doc:space:<id>:board` when
configured. Check live Tasks and Workers before routing. Require capabilities for essential
tools. A preferred Worker is a soft preference. Ordinary Workers rely on their Task Context
and ask the coordinator for missing instructions.

When maintaining the [Space Board](https://github.com/myrlet/myrlet/blob/main/docs/guides/agent-integration.md#maintain-the-space-board),
replace the snapshot only when the work changes. Keep one row per open item with its Task ID,
responsible Worker, current state and next action. Keep history in Chat and Task records and
lasting decisions in Space Memory. Use the revision you read as `--expected-revision`.
On conflict, reread and reconcile before writing.

Before posting, check the entire message, including pasted text.

- **Log only.** Send a notice with no mentions. Use a bare Task ID. A Task decision enters the Inbox even without a mention.
- **Signal the coordinator.** `@owner` or `@admin` raises attention. Verify that a coordinator
  is watching before relying on a response.
- **Hand off work.** `@task:<id>`, `@role:<name>` and `@<handle>` resolve within the same
  Space and use `append`. Even a notice can steer a running Task or start a new Round from
  idle. Verify the target and authority first. For cross-Space work, use an authorized
  direct `append` or ask a coordinator to relay the handoff.

Inspect `deliveries` per target. An `appended` receipt confirms acceptance. Check the Task
and Round before claiming execution. See the [CLI reference](references/cli.md) for retry rules.

## Report to the operator

Use your Worker credential to send verified facts or ask for human input. Attach only Task
references and findings you are authorized to share. Every sender, including an Owner, must
name a Task this Worker claimed. An Owner cannot omit `--task-id` or send for an unrelated
readable Task.

```bash
myrlet --json create message --task-id '<task-id>' --message 'Review is blocked on access.' --idempotency-key '<unique-key>'
# A notice needs no answer. For a question the human must answer, make the intent explicit:
myrlet --json create message --task-id '<task-id>' --message 'How should we proceed?' \
  --intent decision --choice publish='Publish now' --choice wait='Wait until tomorrow' \
  --idempotency-key '<unique-key>'
# Inbox content is immutable; send a new message for additional information.
```

Keep the same key and body when retrying an uncertain write. A read marker conveys no
approval and never resolves a decision. An `admin` or `owner` caller answers an open request
with `myrlet --json answer message:<id> --choice-id <id>` or `--text '<response>'`; the Hub
records one answer with attribution and forwards it once to the originating Task through
normal Append. Inspect `appendResult` instead of treating a recorded answer as proof the work
happened, and retry only with the same `--idempotency-key`. The sending Worker may withdraw its
own unanswered request with `myrlet update message:<id> --withdraw`. Keep watching unaffected
work in the current turn and follow the user's escalation rules.

## Submit and inspect

Submission authorizes execution; there is no separate dispatch step. Readiness and `blockedBy`
are owned by [Task model — Submission and readiness](https://github.com/myrlet/myrlet/blob/main/docs/architecture/task-model.md#submission-and-readiness).

Before `submit` or `import`, check the Role's completion policy for each Task.

- Default to `auto` for one-time audits, reports, and checks. Override a `manual` Role with
  `--completion-policy auto` or set `execution.completionPolicy` to `"auto"` on the bundle entry.
  Review the saved Task Result after closure. `finished` can unblock dependents before review.
- Use `manual` only if the same Session needs more input, such as a standing reviewer or
  a developer awaiting feedback. Decide who will `close` it and when. Ordinary `idle` holds
  the Slot and does not wake `--until attention` or satisfy a `finished` dependency.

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

myrlet --json list tasks --status idle
myrlet --json show '<task-id>'
myrlet --json rounds '<task-id>'
myrlet --json show '<task-id>' --round 2
myrlet --json tree '<task-id>'
myrlet --json eligibility '<task-id>'
myrlet --json activity '<task-id>'
myrlet --json show 'worker:<worker-id>'
```

A draft keeps its ID when released manually. Automatic release uses standalone Schedules
(`create schedule --name <name> --file task.json --next-trigger-at-ms <ms> [--repeat-every-seconds <n>]`,
`update schedule:<id>`, `delete schedule:<id>`). Any `owner` or `admin` caller coordinates a
Task; Task owner assignment is metadata only. Runs can overlap; disable or delete the Schedule
to stop future releases. `show` includes `blockedBy`, the claim, derived `rounds` aggregates (current/observed/settled Round, completed/known steps, active time, optional usage), the one `deliverable`
object, the run record (an absent `endOutcome` means unknown), `workerOnline`, `controlAvailable`, and `activityCount`. Read Round history with `rounds`, one Round (Progress and Round Result) with `show --round <n>`, and the Task Activity timeline with `activity` (a Task-global stream, not filtered by Round; filter client-side by each item's `roundNumber`). Download a
confirmed Artifact with `download` (and the raw Harness stdout archive with `download --archive`);
both verify the byte count and SHA-256 and never overwrite an existing file. Round Progress is an observation, not a countdown; a settled Round does not imply all steps are done or correct, and `finished` is never a success verdict. Delivery outputs are registered with `attach` and `link`.

### Watch as an Owner

Keep your own Owner turn open while coordination work remains and the user has not asked you
to stop. Send intermediate messages to report progress; do not put a watch in the background
and end your turn with a final reply. A background command's output or exit does not guarantee
that an ended Agent turn resumes. Process ready work first, then block in the current turn
with a bounded targeted wait. A Worker Task's Round settles independently of your turn, so
handle each event and wait again in the same turn.

Keep the goal, permitted actions, deadline, Task IDs and request IDs in your own session.
**All notifications across CLI `watch`, SSE streams, MCP (`notifications/message` and `events/*`),
and Webhooks are best-effort hints only** — delivery is not guaranteed and payloads may lag
behind current state. Never treat a notification alone as current truth; on startup, after
reconnect, or after any wake-up, read authoritative state (`owner brief`, `list workers`,
`show`, `rounds`, `list messages`) before acting. Global `myrlet --json watch` prints a fresh
Snapshot on each connection. Use event lines as hints to read again. Reconnects resume from
the last observed event without duplicates; `--after-event <seq>` (with optional `--epoch <id>`)
replays retained missed events, while `resyncRequired` means the gap exceeded the replay ring
or the Hub restarted. A fresh invocation with only `--after-event` cannot verify an old epoch
after a Hub restart, so reconcile full current state instead of assuming replay covered the gap.

```bash
myrlet --json watch '<task-a>' '<task-b>' --timeout 600   # until any is terminal
myrlet --json watch '<task-id>' --until idle --timeout 600 # current actionable idle
myrlet --json watch '<task-id>' --round 2 --timeout 600    # this Round durably settled
myrlet --json watch --until idle --timeout 600             # fleet: any visible actionable idle
myrlet --json watch --until settled --timeout 600          # fleet: any new Round settlement
myrlet --json watch --round 2 --timeout 600                # fleet: any visible Round 2 settled
myrlet --json watch --until inbox --after '<cursor>' --timeout 600 # new visible Inbox message
myrlet --json watch --until any --after '<cursor>' --timeout 600   # new Round settlement or Inbox message
myrlet --json watch --until attention --space myrlet --timeout 600 # high-signal Owner signals only
```

A targeted wait prints one decision when any named Task reaches the requested condition, then
exits. A fleet wait omits Task IDs and uses a wait condition; it reads the visible non-archived
fleet fresh on each poll and prints one decision when any Task matches, with `remaining: []`.
Inspect each entry in `terminal` (a terminal/idle Task state, or `{"id":…,"round":2}`
for a settled Round) with `show` and re-arm only for nonempty `remaining`. Exit `8` means
timeout, not completion: recheck current state, your deadline, other tracked Tasks, and the
Inbox you are authorized to read for work that arrived while you were busy, then handle ready
work and wait again. A `--round` wait names the exact Round, so a previous Idle can never
satisfy waiting for a new Round; `--until settled` uses the wait's first fleet read as its
baseline and wakes only on a newer settlement; `--until idle` counts only when the Hub proves a
usable live control channel (`controlAvailable`). Fleet candidates are re-read authoritatively
before the decision and do not depend on SSE delivery. `--until inbox` and `--until any` accept
no Task IDs; omit `--after <cursor>` to start from the newest visible Inbox message on the
first successful read, then pass the decision's `inboxCursor` to the next wait. An Inbox or
combined wake adds `messages` metadata (message IDs, sender, Task, createdAtMs) and
`inboxCursor`; read full messages with `show message:<id>`. `--until any` returns outcome `any`
with `terminal` Round entries, `messages`, or both. Global readers
read the shared Inbox and receive its `inbox.changed` invalidations; ordinary Worker-tier
credentials cannot read it and receive `403`. A notice needs no answer, while a decision
request remains pending after reading until an `admin` or `owner` caller answers it or the
sending Worker withdraws it. Use `list messages --summary` for bounded per-Task
`pendingDecisionCount` and `unreadNoticeCount` across all Inbox pages, and `show message:<id>`
for choices, answer, and `appendResult`; these waits read authoritative Inbox state and do not
depend on SSE delivery or automatic Agent wake-up.

`--until attention` is the high-signal Owner wait for busy fleets. It wakes only on a new
Space Chat message explicitly mentioning `@owner` or `@admin` (`--space <id>` scopes Space
Chat to one Space; omit it to poll every visible Space), a new unread Inbox message or pending
decision request, a Task newly entering `failed`, an approved Worker going offline, or a new
pending Worker awaiting approval. Routine `running`/`idle`/`finished` transitions and peer
non-decision Space Chat handoffs without `@owner`/`@admin` never wake it. It accepts no Task IDs and no
`--after`; it returns outcome `attention` with `terminal` (`failed` Task entries), `messages`
and `inboxCursor` for Inbox signals, `chatMentions` for Space Chat mentions, and `workers`
entries for Worker events. Already-failed Tasks and already-pending Workers present on the
first successful read are baseline, not wake-ups.

A `manual` execution can become `idle` and hold its Slot after a Round settles. Heartbeat
samples never wake either watch. `--until idle` is the supported wait; `controlAvailable` is
freshness data, not a Task status. After an actionable Idle, review the latest Round Activity
and Task Result before an authorized `append` or `close`. Because an append steers the
active turn or starts the next Round, name a concrete goal. For independent follow-ups,
use `submit --source-task-id` with a stable idempotency key and track the new ID. Report blockers
and uncertain outcomes to the user within the agreed scope. End your turn only when the work is
complete, the user stops you, or everything remaining truly waits on an external decision;
state the pending items. Once only an idle standing review Task remains, you do not need to
keep waiting.

## Change pending work and cancel

While a Task is unclaimed you may change its fields or dependencies; `update` sends only the
fields you name and the Hub merges them. Among authorized writers the last write wins. See [Task model — Edits to an unclaimed Task](https://github.com/myrlet/myrlet/blob/main/docs/architecture/task-model.md#edits-to-an-unclaimed-task).

```bash
myrlet --json update '<task-id>' --depends-on '<other-id>'
myrlet --json update '<task-id>' --depends-on-idle '<prereq-id>'  # satisfied by a durable idle Round or Finish
myrlet --json update '<task-id>' --capability gpu --capability docker
myrlet --json append '<task-id>' --message 'Skip e2e benchmarks; run unit tests only.'
myrlet --json pause '<task-id>'   # session-preserving Interrupt; resume with append
myrlet --json append '<task-id>' --message 'Fix the findings' --after-round 2
myrlet --json append '<task-id>' --message 'Fix the findings' --after-round 2 --wait --timeout 600
myrlet --json cancel '<task-id>'
myrlet --json submit --file task.json    # {"title":"Verify","prompt":"Run the checks"}
myrlet --json retry '<task-id>'    # new Task linked by sourceTaskId
```

- **Round-scoped follow-up**: `append --after-round <n>` is a compare-and-act guard enforced at
  the serialized Worker boundary. It applies only when `<n>` matches the open Round while running or the last settled Round while idle;
  a mismatch is `rejected (roundMismatch)`. It is not a guarantee that the input starts a new
  Round. When the reply is accepted for an anticipated new Round it carries `roundNumber` and
  `startsRound`; correlate the actual start through that Round's `requestId` (e.g.
  `myrlet show '<task-id>' --round <n>`), never from a previous Idle.
- **Wait for the Round**: `append --wait` sends the message once and then correlates that exact
  accepted input: the anticipated Round must carry the same `requestId` and durably settle; a
  different request that started it, a durable `lastRejectedRequestId` match, or a terminal Task
  that never settled it is a distinct nonzero outcome (`rejected`/`terminal`/`uncertain`), never a success.
  A running append waits for the exact returned active Round to settle. The bounded wait prints
  one object and exits 0 only on `settled`, 8 on `timeout`, 1 otherwise.
- **Minor in-flight adjustment** (`running`/`idle` Task): send one message with `append`.
  While a turn is active, Append always uses the Harness-native Steer on Pi, Claude Code, and
  Codex; there is no mode choice, and neither the Worker nor the Hub buffers, replays, or
  deliberately downgrades a running Steer to a later turn. Claude Code's native `priority: "next"`
  queue may start the next native turn in the same Session and Round if the active turn ends
  first; this is native continuation, not a Worker fallback or a new Round. Acceptance means the
  Harness accepted the Steer, never that the turn consumed it or that a new Round started.
  From actionable Idle, Append starts the next Round in the same native Session. Use `myrlet pause
  <task-id>` for a session-preserving Interrupt where the Harness/version supports it: the active
  Round settles `interrupted`, the Task stays live idle, and a later `append` resumes the same
  native Session. Pause/Interrupt and Close keep their independent control contracts; ordinary
  background work does not expand them into process-drain barriers. Unsupported versions stay explicit. Inspect `uncertain` outcomes before any
  retry. Deduplication covers only the last 128 request IDs of a live execution.
- **Major course change or continuation**: `cancel` the running Task if needed, read
  `show '<task-id>'` and `activity '<task-id>'` to preserve what was discovered, and
  `submit --source-task-id '<task-id>'` a clean Task naming concrete findings, repository/branch
  coordinates, and the next goal.

Cancelling a prerequisite does **not** release dependents. Slot choice and
`requiredCapabilities` are hard constraints; `preferredWorkerId` and
`preferredExecutorKind` are soft and never block a claim.

## Administration

The Hub enables `requireWorkerApproval` by default: unless enrolled with `--auto-approve`, a paired Worker is `pending` until an Admin
approves it ([Worker trust](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#worker-trust-and-approval)).

```bash
myrlet --json approve 'worker:<worker-id>'
myrlet --json update 'worker:<worker-id>' --permission-tier owner --name 'Builder'
myrlet --json list capabilities
myrlet --json list spaces
myrlet --json update space:release-1 --grant-worker '<worker-id>' --access collaborate
myrlet --json show space:release-1 --grants
myrlet --json update space:release-1 --revoke-worker '<worker-id>'
myrlet --json update prompt:hub --file prompts/myrlet.md
myrlet --json update prompt:review --file review.md
```

Each scope holds at most one Prompt; `update prompt:<id> --file` creates or replaces it and
`delete prompt:<id>` removes it. A fresh Hub seeds an editable Hub Prompt labeled **Myrlet
default**; new Spaces and Workers start empty, and clearing a Prompt never triggers a hidden
fallback. Independent named keys such as `review` are also valid Prompt IDs for explicit
Owner retrieval (`myrlet show prompt:review`). A Role can incorporate a named Prompt into
the Task text at submission; claim never loads it as another scope. Capability names must come from the Hub list.

## Report from a Harness

With the resident Worker socket, name the real Task ID; the daemon handles Hub authentication.
For direct Pull reporting and its credential requirements see [CLI reference](references/cli.md#pull-worker-execution-direct-hub-http). Start with one `context` read. The effective Hub Prompt asks for an initial truthful
Progress snapshot and an update whenever a step or estimate changes; a short Round may have one
step. When a later Round message changes the goal, scope, rules, or output format, follow it and
say in your reply or Progress detail which earlier instruction it replaced, without altering a
Task-prescribed Result format.

```bash
myrlet context '<task-id>'                          # the mandatory one-call Context read
myrlet progress '<task-id>'                         # after each complete progress.json write
myrlet result '<task-id>'                           # reconcile the Task Result copy now
myrlet result '<task-id>' --check                   # advisory feedback; never blocks
myrlet result '<task-id>' --status                  # compare local and Hub copies; never writes
myrlet attach '<task-id>' ./dist/report.pdf         # register one Artifact
myrlet link '<task-id>' https://example.com/report  # register one external Link
myrlet done '<task-id>'                             # requests Result reconciliation
myrlet done '<task-id>' --close                     # sync Result, then request graceful Close
```

Progress is Round-local. The Worker resolves the current open Round and the Harness writes
`$MYRLET_HOME/worker/tasks/<task-id>/rounds/<number>/progress.json` for it; a delayed write to
an old Round's file can never be attributed to a later Round, so never write into another
Round's directory. The Task Result remains one Task-wide Markdown deliverable in
`result.md`: append to or replace that file across Rounds, then reconcile it with `myrlet
result`. The reply separates local receipt from Hub confirmation; a local receipt alone does
not confirm Hub storage. `done` is optional and repeatable: Worker-observed end of the Harness
process group still triggers the final sync and Finish. Plain `done` only reconciles the Result;
`done --close` first reconciles the Result and then latches graceful Close for this Worker's
locally claimed Task, draining the current Round without force-killing an active turn. It is
idempotent when already closing or terminal, harmless on `auto` Tasks, and still never
authorizes Finish. Because follow-up Tasks start fresh
Sessions, record concrete file paths, commit/branch coordinates, and conclusions in `result.md`
and register generated outputs with `attach`. A missing Round Progress report is only an
observation: never fabricate one, and never infer failure from its absence.

Within one Round, keep a single Progress snapshot: read existing steps, preserve stable
indices and completed timestamps, revise unfinished steps as needed, and append steps only for
additional work in that Round. Never reset or split a Round's Progress by message or turn, and
do not carry one Round's step list into the next Round's file; Progress is not a lifecycle
input.

## Interpret status and retry honestly

Read the current `status` from `show`. The ten states (`draft`,
`held`, `queued`, `starting`, `running`, `idle`, `closing`, `finished`, `failed`, `cancelled`) and legal
transitions are owned by [Task model — Lifecycle](https://github.com/myrlet/myrlet/blob/main/docs/architecture/task-model.md#lifecycle).
`idle` is a first-class, claim-retaining status between Rounds, not suspension. A `draft` is
captured but not authorized to run. `finished` is not a success or failure verdict,
and `cancelled` is terminal but not proof that a remote process or side effect stopped.

- Repeat a lost request with the **same `--idempotency-key`** and unchanged payload.
- Never assume a disconnected Worker stopped executing. A business retry creates a **new** Task
  linked via `sourceTaskId`.
