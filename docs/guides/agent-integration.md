# Owner Agent Guide

By the end of this guide, an Owner Agent will be able to authenticate, submit a Task, follow its Rounds, send in-flight guidance or new idle input, cancel, read Round and Task results, and decide whether to follow up or retry. The Owner Agent keeps the user's conversation, planning, and decisions in its own session (for example a local Claude Code, Codex, or Pi session equipped with the [Myrlet Agent Skill](../../skills/myrlet/SKILL.md)), delegates scoped work to remote Workers over `myrlet`, and evaluates the result. The embedded Web UI stays a read-only Task monitor and Admin console. It never selects a Worker for a claim and never waits for the Hub to declare success or failure.

This guide is about the Owner Agent that submits, observes, pauses, and coordinates Tasks. It is not the Worker Harness that executes a claimed Task; that execution-side workflow is covered in [Worker Harness Execution](worker-harness-execution.md).

An Owner Agent coordinates rather than executes: it does not implement, review code, merge, or deploy. It submits Tasks with constraints for eligible Workers to claim, watches every live Task and acts when a Round settles, relays each Deliverable to its next step, closes finished or superseded Tasks to free Slots, and reports state. Check only that a Deliverable is the expected kind for its step (for example a pull request URL and head for development, or a verdict table for review); do not re-review diffs, CI logs, or review comments yourself.

Use an `owner` API credential, a Worker promoted to `owner`, or an Admin credential. If you still need a paired Worker, start with [Getting started](getting-started.md). Exact commands are in the [CLI reference](../../skills/myrlet/references/cli.md); authorization semantics are owned by [Authorization](../architecture/authorization.md#principals-and-permission-tiers); the wire contract by [Hub API](../architecture/hub-api.md).

**Task is the unit of work; Round is the unit of interaction; Idle separates Rounds.** Keep one Task per ongoing collaboration and let Rounds carry the review/fix or discussion passes. Do not create a new Task for each pass or add cyclic dependency edges between two Tasks.

## Authenticate

```bash
# Recommended for external Owner bots or operator machines (no dummy Worker required):
# Ask Admin to run `myrlet create credential --tier owner`. Paste the issued token at the prompt.
myrlet login --hub-url 'https://hub.example.com'

# Or, if running on an enrolled Worker promoted to the `owner` tier:
export MYRLET_HUB_URL='https://hub.example.com'
export MYRLET_HOME='/var/lib/myrlet-agent'
```

External Owner bots and read-only automation scripts should use a scoped CLI/API credential (`--tier owner` or `--tier readonly`) stored at `$MYRLET_HOME/credentials.json`, rather than pairing a dummy Worker. A managed Worker or Harness running on a Worker host uses its Worker credential at `$MYRLET_HOME/worker/credentials.json` and inherits the Hub-assigned `worker` or `owner` tier. Confirm the credential, tier, and Hub your environment selects before acting: `myrlet whoami` reports the selected credential without sending it. Ordinary lookup reports a stored CLI/API credential first, while a Worker-launched Harness sets `MYRLET_CREDENTIAL_MODE=worker` and reports only its bound Worker credential, failing rather than falling back when that credential is missing or mismatched. Never place tokens in command arguments, committed files, Task prompts, or logs.

## Report to the operator

Use the Worker credential for sending. If the CLI selects an Admin credential, use the intended Worker home without an Admin override. Every sender, including an Owner, must reference a Task its own Worker claimed; an Owner cannot omit `--task-id` or send for an unrelated readable Task. The reference never expands Task access.

```bash
myrlet --json create message --task-id '<task-id>' --message 'Review blocked on missing access.' --idempotency-key '<unique-key>'
# A notice needs no answer. To request an explicit decision:
myrlet --json create message --task-id '<task-id>' --message 'How should we proceed?' \
  --intent decision --choice publish='Publish now' --choice wait='Wait until tomorrow' \
  --idempotency-key '<unique-key>'
# Inbox messages are immutable after creation; answer an open request as Owner-tier or Admin:
myrlet --json answer 'message:<id>' --choice-id publish --idempotency-key '<unique-key>'
```

Keep the returned message ID. An answer records one choice ID or nonblank free text with attribution and forwards it once to the immutable originating Task through the existing Append control path; inspect `appendResult` because a recorded answer never proves the requested work happened, and a closed Task surfaces its existing control outcome. For a lost reply retry the same request with the same key. Fetch current state with `show` because a replay returns the original response.

Record an observed product defect in your own notes before saying it is recorded, and open an issue only when the maintainer asks.

Global readers (`readonly`, `owner`, `admin`) can read the shared Inbox; ordinary Worker-tier credentials receive `403`. In the Web UI, an Admin session can open **Inbox** as a compact inline feed with **All**, **Pending Decisions**, **Notices**, **History**, and **Shared Unread** filters. Messages expand in place while the selected row stays anchored, linked Tasks and Space Chat messages can be opened directly, and **Mark read for all** / **Mark unread for all** changes the shared marker for everyone. Pending decisions show their choices as one flat, directly selectable set; a custom reply opens only on demand, and every answer goes through **Review** then **Confirm** before one permanent reply is forwarded. Filtering for pending decisions keeps paging for a requested older decision instead of treating an unloaded page as empty, and empty states name their scope—Shared Inbox, a Task, or loaded messages only—with a recovery action. The shared Inbox survives Hub restarts. You can also use the CLI and wait for new messages without writing your own polling loop:

```bash
myrlet --json list messages --limit 20
myrlet --json list messages --summary
myrlet --json show 'message:<id>'
# Admin only: choose the desired shared read marker.
myrlet update 'message:<id>' --read
myrlet update 'message:<id>' --unread
# Alternative for the originating Worker only: withdraw an unanswered request.
myrlet update 'message:<id>' --withdraw

# Return to a global reader for Inbox waits.
# Wait for a new visible Inbox message; pass the previous inboxCursor with --after.
myrlet --json watch --until inbox --timeout 600
# One wake for either a new fleet Round settlement or a new Inbox message.
myrlet --json watch --until any --timeout 600
```

Inbox content is immutable after creation: replacing or appending Markdown is removed. Admin alone sets or clears the shared read marker with `update message:<id> --read` / `--unread`; reading or marking unread does not resolve a decision. A decision request remains pending until an `admin` or `owner` caller submits one answer or its originating sending Worker withdraws it with `--withdraw`. An answer accepts a supported choice ID or nonblank free text (`Other` is never required) and is forwarded once to the originating Task through existing Append; the recorded `appendResult` is the ordinary control outcome and never proves the work happened. Human `list messages` and `show message:<id>` output leads with the originating Task title and ID, then the sending Worker name or short ID; when an authorized Task read cannot provide a title, the Task ID is shown instead. `list messages --summary` reports bounded per-Task `pendingDecisionCount` and `unreadNoticeCount` aggregated across all Inbox pages, so a pending decision is visible even when its message is beyond the first page. Message creation, answers, and withdrawals publish `inbox.changed` on global event streams after commit, and the blocking waits read authoritative Inbox state so a missed SSE hint cannot lose the wake-up. A watch decision carries `messages` metadata when messages matched and `inboxCursor` whenever a cursor is known; read the full message with `show`, then pass that cursor to the next `--after`. Without `--after`, the wait uses the newest message on its first successful read as the baseline. A useful instruction for an unattended Owner is “Send verified outcomes and requests for my input to the Inbox. Keep watching unrelated Tasks. Wait for my explicit decision on the blocked work.”

## Standard loop

### 1. Observe

Read the global `GET /v1/snapshot` (or `myrlet --json list tasks` and `myrlet --json list workers`) to inspect Tasks, trees, blockers, Workers, capabilities, active claims, Round statistics, connectivity, and claimable Task IDs. The Snapshot is a bounded observation, not a reservation or concurrency authority.

On startup, takeover, or reconnect, confirm the credential and Hub, read `myrlet --json list workers`, `myrlet --json list tasks`, and the open pull requests for your repositories, then decide the next step for every live Task and prepare a bounded targeted or fleet/Inbox wait in the current turn instead of a watch per Task. Find a Worker by capability, display name, role, permission tier, online state, and free Slots rather than hard-coding its ID, and re-read the inventory when routing. Identify the standing review Task as the live Task carrying a known tag such as `review` on the Worker that holds the review account's capability. Read your own recorded defects before acting.

### 2. Submit

Submission **authorizes execution**. Before submitting a Task or importing a bundle, decide whether anyone needs to send more input to the same Session after the Round ends.

- Use `auto` for a one-time audit, report, or verification. Review the saved Task Result after the Worker releases the Slot. A Task submitted with `--depends-on` can run once all its prerequisites are `finished`, even if nobody has reviewed their output yet.
- Use `manual` only when the Session needs further input, such as a standing reviewer taking new requests or a developer addressing feedback. Name who will `close` the Task and when. An `idle` Task still holds its Slot and leaves `finished` dependencies waiting.

Check the Role before submission. If it defaults to `manual`, override it for a one-time review with `--completion-policy auto` or set `execution.completionPolicy` to `"auto"` on that bundle entry. You can change the [completion policy](../architecture/task-model.md#execution-completion-policy) only before a Worker claims the Task.

```bash
myrlet --json submit \
  --idempotency-key release-notes-review-1 \
  --completion-policy auto \
  --title 'Review the release notes' \
  --prompt 'Check the release notes against the changes in this checkout.' \
  --preferred-executor-kind codex

myrlet --json show '<task-id>'
```

For a task tree, pass `--parent-task-id` and sibling `--depends-on` (Finish) or `--depends-on-idle` (durable idle Round or Finish) references, or import a bundle of up to 100 Tasks with local `clientRef` or `@handle` references and optional YAML templates, `--var`, and `--dry-run` (see [CLI reference](../../skills/myrlet/references/cli.md#task-coordination)). Readiness, `held`/`queued`, and `blockedBy` are owned by [Task model — Submission and readiness](../architecture/task-model.md#submission-and-readiness); Bundle rules are owned by [Task model — Task Bundle Import](../architecture/task-model.md#task-bundle-import).

### 3. Diagnose blocked work

A `held` Task names its blocking dependency IDs, statuses, and conditions in `blockedBy`. To unblock it, finish the prerequisite, let a manual prerequisite settle a durable `idle` Round for an `idle` condition, or edit the Task's `dependencies` to point at other same-Space siblings. Cancelling a prerequisite does **not** cascade; dependents stay `held` until edited or cancelled unless a durable `idle` Round already satisfied the condition. `myrlet eligibility <task-id>` reports claimability and diagnostics without changing state.

### 4. Watch

Keep your own Owner turn open while coordination work remains and the user has not asked you to stop. Send intermediate messages to report progress; do not put a watch in the background and send a final reply, because a background command's output or exit does not guarantee that an ended Agent turn resumes. Process ready work first, then block in the current turn with the bounded targeted waits below. Read authoritative state after each wait, handle ready work, and wait again; a Worker Task's Round settles independently of your turn.

`myrlet --json watch` prints a Snapshot on each connection, then invalidations. Save `eventSeq` and `epochId` together. Pass `--after-event <seq> --epoch <id>` on restart; a sequence alone cannot detect a new Hub epoch. Reconcile authoritative state on reconnect and `resyncRequired`.

For a known batch, wait with `myrlet --json watch '<task-a>' '<task-b>' --timeout 600`. It prints one decision object when any named Task is terminal (`finished`, `failed`, or `cancelled`), exits `0`, and leaves every unverified ID in `remaining`. Reaching the deadline exits `8` with `outcome: "timeout"`. Exact modes are in the [CLI reference — Watch](../../skills/myrlet/references/cli.md#watch).

For interaction boundaries, wait on the fact you actually need instead of polling an ephemeral state. Omit Task IDs to watch the visible fleet, so a Task or Round you did not know up front still wakes the wait:

```bash
# Current actionable idle: the current connection proves a usable live control channel.
myrlet --json watch '<task-id>' --until idle --timeout 600

# A specific Round is durably settled and its Round Result can be read.
myrlet --json watch '<task-id>' --round 2 --timeout 600

# Fleet wait: any visible Task becomes actionable idle.
myrlet --json watch --until idle --timeout 600

# Fleet wait: any visible Task settles a new Round after the wait starts.
myrlet --json watch --until settled --timeout 600

# Fleet wait: any visible Task has this exact Round durably settled.
myrlet --json watch --round 2 --timeout 600

# Inbox wait: a new visible Inbox message after the cursor or baseline.
myrlet --json watch --until inbox --after '<inboxCursor>' --timeout 600

# One blocking wait for a new fleet Round settlement or a new Inbox message.
myrlet --json watch --until any --after '<inboxCursor>' --timeout 600

# High-signal Owner wait: only @owner/@admin Space Chat mentions, Inbox attention,
# newly failed Tasks, or Worker offline/pending approval.
myrlet --json watch --until attention --space '<space-id>' --timeout 600

# Resume an attention wait with the saved Hub epoch.
myrlet --json watch --after-event '<eventSeq>' --epoch '<epochId>' --until attention --space '<space-id>' --timeout 600
```

`--until idle` uses only current-connection freshness data (`liveTaskIds`), never a stored execution state or a prior idle sample. `--round <n>` wakes only after that exact Round settles; `--until settled` establishes the visible fleet's settled-Round baseline on its first successful read and wakes only when a newer Round settles. `--until inbox` establishes or resumes from the visible Inbox cursor and returns outcome `inbox` with `messages` metadata and the newest `inboxCursor`; `--until any` combines the fleet settlement baseline with the Inbox cursor and returns outcome `any` with `terminal` Round entries, `messages`, or both. Omit `--after` to start from the newest visible message on the first successful read. `--until attention` returns outcome `attention` and wakes only on a new Space Chat message that explicitly mentions `@owner` or `@admin` (`--space <id>` scopes Space Chat polling to one Space; omit it to poll every visible Space), a new unread Inbox message or pending decision request, a Task newly entering `failed`, an approved Worker going offline, or a new pending Worker awaiting approval. It ignores routine `running`/`idle`/`finished` transitions and peer Space Chat chatter, accepts no Task IDs or `--after`, and reports matched signals in `terminal` (`failed` Task entries), `messages` with `inboxCursor`, `chatMentions`, and `workers`. Every wait prints one decision object and exits, re-reads candidate Tasks authoritatively before returning, and does not depend on SSE delivery. With `--after-event <seq>`, a wait also opens the resumable Hub event stream from that sequence; replayed or live invalidations for failed Tasks, settlements, Inbox changes, Worker offline, or pending approval become extra wake triggers confirmed by the same authoritative reads. The decision then includes `eventSeq` and `epochId` so you can save the cursor for the next call; if the Hub reports `resyncRequired` because the cursor was evicted or the Hub restarted, the decision sets `resyncRequired: true` and you must reconcile with full `list`/`show` reads instead of assuming replay covered the gap. A fleet, Inbox, or attention wait has no fixed target list, so its `remaining` is `[]`; inspect `terminal`, `messages`, `chatMentions`, and `workers`, then read the full Task state, Round output, or message by ID. Global readers share Inbox visibility and receive `inbox.changed`; ordinary Worker-tier credentials cannot read the Inbox.

Exit `8` is a timeout, not completion. On timeout or after any wake, recheck authoritative state, other tracked Tasks, and the Inbox you are authorized to read for work that arrived while you were busy, then handle ready work and wait again. After reconnect or resume, reread tracked Tasks and handle any unhandled Rounds before waiting. End your turn only when the work is complete, the user stops you, or every remaining item truly waits on an external decision; state the pending items. Once only an idle standing review Task remains, you do not need to keep waiting.

### 5. Let Workers claim

A `queued` Task is claimable. The Hub wakes an eligible Worker and exactly one claim wins; you never choose the Worker for a matched claim. Slot choice and `requiredCapabilities` are hard constraints; `preferredWorkerId`, `preferredExecutorKind`, and `preferredExecutorName` are soft preferences and never block a claim. See [Wakeup and claim](../architecture/worker-protocol.md#wakeup-and-claim).

A committed claim moves the Task to `starting`; actual execution opens a Round and moves it to `running`. Claim and Slot stay attached across Rounds until a confirmed Finish.

### 6. Steer in flight, or start the next Round

While a Task is `running` on a Harness Executor, `append` always uses the Harness-native Steer; there is no mode choice, and neither the Worker nor the Hub buffers, replays, or deliberately downgrades a running Steer to a later turn. Claude Code's native `priority: "next"` queue is the explicit exception: if the active turn ends first, it starts the next native turn in the same Session and Round. From `idle`, `append` starts the next Round in the same live Session. Acceptance means only that the Harness accepted the Steer, never that the turn consumed it or that a new Round started. Exact flags and replies are in the [CLI reference](../../skills/myrlet/references/cli.md#task-coordination):

| Harness Executor | `append` while a turn is active | `pause` |
| --- | --- | --- |
| Pi | native `steer` | supported |
| Codex | `turn/steer` with `expectedTurnId` | supported (`turn/interrupt`) |
| Claude Code | stream-json `user` with `priority: "next"` and UUID | supported with native capabilities (receipt + cancel queued) |
| ACP | `unsupported` (no Steer) | supported (`session/cancel`) |

If the installed Harness version reports `unsupported` (for example an older Claude Code without the required capabilities), wait for actionable Idle or keep the unsupported outcome explicit; do not silently downgrade a running Steer to a later turn. `myrlet pause` is the session-preserving Interrupt: it stops the active native turn where supported, settles the Round as `interrupted`, keeps the claim, Slot, and Session live in Idle, and a later `append` resumes the same Session. Pause/Interrupt and Close keep their independent control contracts and are not expanded into process-drain barriers for ordinary background work; `cancel` and the execution timeout remain hard stops. Do not cancel and resubmit for a rule or wording change.

- **Minor course correction**: send one in-flight message with `myrlet --json append '<task-id>' --message '...'`. Repeat an `uncertain` request with the same `--request-id`.
- **Next interaction after idle**: again `append`; accepted idle input stays `idle` until actual work opens the next Round in the same native Session, moving directly to `running`.
- **Guard against drift**: add `--after-round <n>` to apply the message only if the open Round (running) or last settled Round (idle) still matches the Round you reviewed. A mismatch returns `roundMismatch` and applies nothing. `--wait` then correlates the exact request ID with the Round that actually starts; an earlier idle never satisfies it.
- **Nothing live**: `taskNotLive` or `controlAvailable: false` means the current connection cannot prove a usable control channel. Do not infer a hidden replay or a reopened stdin.
- **Wrong direction, close, or cancel**: do not leave remote Slots running or try to park them. `close` is graceful: it accepts no new input and drains already accepted work, which can still complete side effects such as opening a pull request. Use `cancel` when work must not finish; it is terminal immediately and its claim and Slot stay attached until the Worker confirms Finish. Tell the maintainer which one you used and why. If the direction is wrong, run `myrlet --json cancel '<task-id>'`, inspect the already-captured Round Results, Task Result, and `activity` output to retain useful discoveries, align on the revised approach locally, and submit a clean Task linked with `--source-task-id '<task-id>'`. If the spec changes while a Task runs, ask the maintainer whether to cancel and resubmit or append the change.

### 7. Evaluate outside the Hub

A `manual` completion Task becomes `idle` after each settled Round, keeping the original Harness and Slot for further Append messages, with explicit graceful Close when the work is accepted. `auto` completion settles and closes without exposing `idle`. See [Task completion policy](../architecture/task-model.md#execution-completion-policy).

Read the Rounds and what they produced: `myrlet --json rounds '<task-id>'`, then `myrlet --json show '<task-id>' --round '<number>'` for that Round's Progress steps and Round Result, the Task Result (`result.md`), Artifact metadata, Links, and `myrlet --json activity '<task-id>'` (a Task-global stream; filter client-side by each item's `roundNumber`). The Round Result is the Round's last complete native output and may be absent; the Task Result is the separately maintained Task-wide Markdown. The run record's optional `endOutcome` reports how the Harness's final native turn ended (`completed`, `failed`, or `interrupted`); absent means unknown and it is never a Task success or quality verdict. Activity is not a verdict. The Hub never judges success or failure. The models are owned by [Harness integration](../architecture/harness-integration.md) and [Deliverables](../architecture/deliverables.md).

Use `rounds.current`, `rounds.observed`, `rounds.settled`, `rounds.completedSteps`, `rounds.knownSteps`, `rounds.activeMs`, and `rounds.usage` to summarize progress honestly. `usage: null` means unknown, never zero; unknown future work means there is no whole-Task completion percentage.

### 8. Follow up or retry

- Task owner assignment is ownership metadata, not an authorization boundary: `owner` and `admin` callers may manage any Task, and `createdByWorkerId` is immutable creator provenance. Take ownership with `myrlet take <task-id>`; see [Task ownership](../architecture/authorization.md#task-ownership).
- Keep the collaboration in one Task across Rounds when it is the same ongoing work. Use a new `submit --source-task-id <task-id>` only for deliberately separate work with fresh native execution; use `myrlet retry <task-id>` to rerun the exact same definition. Copying or retrying never cancels or overwrites the source Task.
- After a Task is `finished`, `failed`, or `cancelled`, verify `claimReleasedAtMs` before assuming the Slot is reusable. `cancelled` and `failed` retain the claim until the Worker confirms Finish.
- Never assume a disconnected Worker stopped executing.

### 9. Run a development and review loop

For a repeatable development workflow, keep one standing review Task and one development Task per change. Discover the review Worker from `myrlet --json list workers` by the capability that holds the review account; do not hard-code a Worker ID in the standing rules. The standing review Task is the live Task carrying a known tag such as `review` on that Worker, with `manual` completion policy and a prompt that reviews the appended pull request at the given head, uses the results it needs before ending its turn and does not rely on late background work after settlement, requests changes only for genuinely blocking findings, otherwise approves without merging, comments on the referenced issue, records non-blocking findings worth keeping in the project's existing centralized tracking issue (for example `<tracking-issue>`), and keeps its Result to the review table. Send a review only when there is a pull request; send spikes and investigations to the maintainer instead. Keep exactly one live review Task.

1. Submit the development Task with `--completion-policy manual`, naming the issue and the standing review Task ID. The development Task opens one pull request on its own branch and appends its own review request to the review Task.
2. Wait on the development Round in your current turn with a bounded targeted watch such as `myrlet --json watch <dev-id> --round <n> --timeout 600`, or use a fleet/Inbox wait such as `myrlet --json watch --until any --timeout 600`. The untargeted global `watch` stream never exits on its own; do not use it as a background completion trigger.
3. When the development Round settles, confirm its Task Result has the pull request URL and head SHA and says the review request was appended. If not, append the request yourself.
4. Wait for the review on that pull request at the exact head, not only for the review Task's Round to settle: a Round can settle before the review is posted. Poll the pull request reviews for one whose `commit_id` equals the head (for example `gh api repos/<owner>/<repo>/pulls/<n>/reviews`).
5. If the review requests changes for genuinely blocking findings, append the review URL to the development Task with `--after-round <n>`. It fixes the same pull request and appends a new review request; go back to step 2. Non-blocking suggestions alone do not trigger rework.
6. If approved, check that CI on that head passes (for example `gh pr checks <n>` and `gh run watch <id> --exit-status`). If CI fails, append the failure to the development Task and go back to step 2.
7. Once approved with green CI, comment on the issue that the pull request is ready for the maintainer, close the development Task to free its Slot, and report. Never merge.

## Run as a background Owner

Run the loop in your existing Harness. Give it a goal, the Task IDs it may manage, a time limit and a clear boundary for decisions that need you. The Hub checks the same permissions as it does for interactive use.

Even as a background Owner, keep the current turn open while coordination work remains and the user has not asked you to stop. Send intermediate messages to report progress; do not put a watch in the background and end the turn with a final reply, because a background command's output or exit does not guarantee that an ended Agent turn resumes. Process ready items first, then block in the current turn with a bounded targeted wait, read authoritative state after it returns, handle the result, and wait again.

Keep the Worker running independently. After a restart with the same data root, a live shim can reconnect to the original Harness, including manual idle executions. Check the original Task ID, Round, `workerOnline`, `controlAvailable` and `claimReleasedAtMs`. A disconnect does not prove execution ended. Resolve uncertain work before resubmitting. Prefer [SIGHUP for reloadable configuration](operations.md#reload-worker-configuration).

For example, keep a review and its fix Task open across several Rounds. Replace the placeholders in this prompt before handing it to your Agent.

```text
Monitor <review-id> and <fix-id> until <deadline>. You may ask for another
round and close both once <acceptance criteria> are met. Report conflicting
findings or missing access to me and pause the affected work.

Keep your current turn open while there is work to coordinate and I have not
asked you to stop. Send intermediate messages to report progress instead of
ending your turn after starting a background command. Process ready items,
then block in this turn with bounded myrlet watch calls. A timeout is not
completion: recheck both Tasks and the Inbox you are authorized to read for
work that arrived while you were busy, handle it, and wait again. After
reconnect or resume, reread the Tasks and handle any unhandled Rounds. You may
end your turn once both Tasks are done, I stop you, or everything remaining
waits on an external decision; state what is pending. Once only the idle
standing review Task remains, you do not need to keep waiting.

On startup or reconnect, use myrlet --json list workers and myrlet --json show
for both IDs. Check the Task Result, the latest settled Round, activity, and
any Inbox messages you are authorized to read before acting. Record each
request ID and observed reply in your own session so you can resume safely.

Wait for the fix Task with myrlet --json watch <fix-id> --round <n> --timeout 600,
or wait on the visible fleet and Inbox with myrlet --json watch --until any --timeout 600
when a Task, Round, or Inbox message may appear after the wait starts. Pass the
last inboxCursor with --after to resume after already-read messages. On timeout,
read both Tasks and the Inbox again. On a fleet Round or Inbox wake, read the
reported Round or message before deciding. If cancelled, report it.

When another fix round is needed, read the Round you just reviewed, then send
the authorized findings once with myrlet --json append <fix-id> --message
'<findings>' --after-round <n> --wait --request-id <unique-id>. A RoundMismatch
or TaskNotLive reply means nothing was applied; investigate before trying again.
A previous idle sample never counts as the new Round. Once satisfied, use
myrlet --json close <fix-id> and myrlet --json close <review-id>, then wait for
terminal status. Report the evidence and any remaining uncertainty at the
deadline or when both Tasks end.
```

An idle Task holds its Slot and stays controllable only while the current connection proves it. A settled Round produces the normal SSE invalidation; a stale idle sample does not. For independent follow-up work, check the current Worker inventory for a suitable preference and use `submit --source-task-id <id>` with a stable idempotency key and only the authorized Context. Add its ID to the next watch.

## Conflict and failure handling

- **`409 Conflict` / `409 InvalidTransition` on an edit**: the Task was claimed while you were editing. The claim keeps the context it committed with. Re-read the Task before deciding again; see [Edits to an unclaimed Task](../architecture/task-model.md#edits-to-an-unclaimed-task).
- **Lost owner:** A different authorized coordinator may continue managing the Task. `take` changes metadata, not authority.
- **Lost response**: repeat the exact request with the **same `Idempotency-Key`**. Never invent a new key because a response timed out.
- **`roundMismatch` on append**: the Task moved past the Round you guarded with `--after-round`. Re-read `rounds` and `show --round`, then decide again. Nothing was applied.
- **`taskNotLive` on append or close**: the current connection cannot prove a live control channel. Do not treat that as proof the process stopped; inspect connectivity, the last settled Round, and Activity, then wait or submit a separate Task.
- **Offline Worker or missing Progress**: absence of Progress is not failure or termination. Inspect the Task's `updatedAtMs` and `activityCount` (`myrlet --json show <task-id>`) or read the Activity timeline (`myrlet --json activity <task-id>`), then decide whether to wait, cancel, or create a separate retry Task.
- **Cancellation and failure**: `cancelled` and `failed` are terminal for the Task immediately and are not proof that a remote process or side effect stopped. Neither becomes `finished` later, and the claim stays until the Worker confirms Finish. A `failed` Task records observed abnormal termination (`reason=terminated`); its dependents stay `held`.

## Low-noise Owner coordination and Space collaboration

Long-running Owner sessions quickly accumulate context when they wake on every Round settlement across a busy fleet (for example, parallel read-only audits or multi-round peer handoffs) and re-read full Task lists on every tick. Keep the Owner loop signal-focused:

- **Prefer the attention wait when peer Tasks coordinate directly:** when development and review Tasks hand off directly via `append`, autonomous `auto` Tasks chain via `--depends-on`, and routine peer handoffs stay in Space Chat without `@owner`, block the active Owner turn on `myrlet --json watch --until attention --space <space-id> --timeout 300`. It wakes only for `@owner`/`@admin` Space Chat mentions, new unread or decision Inbox messages, newly `failed` Tasks, an approved Worker going offline, or a new pending Worker awaiting approval. Use `myrlet --json watch --until inbox --after <inboxCursor> --timeout 300` when you intentionally track only the shared Inbox. Reserve Inbox messages and `@owner` mentions for events that truly require Owner or maintainer action (`[merged]`, `[blocked]`, `[partial]`, `[decision-needed]`, or hard runtime failures).
- **Use timeout as a lightweight backstop, not a full dump:** when a bounded wait times out with no new Inbox messages, check only the specific live statuses you need (for example `myrlet --json list tasks --status running` and `--status idle`, or `myrlet --json show <task-id>` on active targets) rather than re-reading dozens of historical `finished` Tasks.
- **Require explicit partial/blocked reporting on `auto` Tasks:** `finished` only proves execution ended, not that every external check succeeded. Instruct `auto` Tasks in their prompt or Space Prompt to post `[blocked]` or `[partial]` to the Inbox whenever an environment or login barrier leaves acceptance checks incomplete.
- **Reset Owner sessions between drained waves:** once a coordinated batch finishes and only an idle standing reviewer remains, record a concise handoff summary and start a fresh Owner session for the next wave to prevent long-context drift.
- **Space collaboration:** reusable static **Roles** and readable Task `@handle`s, **Space Chat** (Task decisions and Task messages mentioning `@owner` or `@admin` also enter the Inbox; explicit `@task`/`@role`/`@handle` mentions wake live Tasks through Task `append`), and coordinator-only **`Hub Memory` / `Space Memory` / `Space Board`** are implemented and specified in [Space Collaboration, Roles, and Coordinator Documents](../architecture/collaboration.md). The Web UI presents Space Chat as a chronological handoff ledger with directional connectors: one arrow for a single recipient, a fork for multiple recipients, a stop bar when nothing is delivered, and a separate rejection marker on a rejected target. Each recipient is paired with its own Hub delivery receipt rather than folding outcomes into the message prose, and authored tags stay separate. **Recent handoffs** summarizes up to the three latest successful live handoffs from source to destination, with the PR when known; the ledger also supports **All**, **Handoffs**, **Selected task**, and participant filters plus search across loaded messages. **Board & Memory** opens the coordinator Documents in a full-workspace reader with Board, Memory, and Hub memory slots, outline, revision history, and edit/preview.

## MCP clients

Instead of invoking the CLI through bash, an MCP-capable client can launch `myrlet mcp` as a stdio MCP server. It speaks newline-delimited JSON-RPC 2.0 on standard input/output; standard output carries only MCP frames and diagnostics go to standard error. Every tool call uses the same `MYRLET_HUB_URL`, credential selection, and server-side authorization as the CLI, so existing Worker/Owner/Admin boundaries apply unchanged and `MYRLET_CREDENTIAL_MODE=worker` still limits a Worker-launched process to its bound Worker credential. Do not put tokens in the command line or client JSON; use `MYRLET_HOME` (Worker credential or stored Admin credential) or the client's inherited environment.

The server exposes `myrlet_list_tasks`, `myrlet_show_task`, `myrlet_submit_task` (including `role`, `handle`, `depends_on`, and `depends_on_idle`), `myrlet_append_task`, `myrlet_close_task`, `myrlet_cancel_task`, `myrlet_retry_task`, `myrlet_chat_post`, `myrlet_chat_list`, `myrlet_list_messages`, `myrlet_answer_message`, `myrlet_show_doc`, `myrlet_update_doc` (with `expected_revision`), `myrlet_watch_attention` (`space_id` and `timeout_seconds`, default 300), `myrlet_stats`, `myrlet_list_workers`, `myrlet_list_roles`, `myrlet_owner_brief`, plus the Worker-execution tools `myrlet_claim_task`, `myrlet_report_progress`, `myrlet_report_result`, `myrlet_register_link`, and `myrlet_settle_task` (which require a Worker credential and direct Hub HTTP). Arguments use `snake_case` as shown by `tools/list`. Successful results carry compact JSON in the text content; a Hub or argument failure returns `isError: true` with the error text, while an unknown tool is a JSON-RPC `-32602` error. `myrlet_watch_attention` returns `outcome: "attention"` when it captured confirmed high-signal signals; a deadline with no signal returns `outcome: "timeout"`. Tool calls run concurrently with stdin processing so `ping`, other requests, and `notifications/cancelled` remain responsive during a long wait. When launched inside a Worker Harness, preserve `MYRLET_CREDENTIAL_MODE=worker` in the client environment alongside `MYRLET_HOME` so a shared HOME never causes an Admin credential to be selected instead of the bound Worker credential. The local server's `initialize` result includes `instructions` directing clients to read `doc:space:<space>:memory` (standing operating contract) and `doc:space:<space>:board` (live state) before submitting Tasks or coordinating in a Space, and warning that all live notifications (`notifications/message`) and watch wakes are best-effort hints rather than guaranteed delivery or current state — always call authoritative read tools before acting.

To generate a ready-to-paste stdio MCP config snippet for your current `MYRLET_HOME` and Hub URL (without printing secrets), run `myrlet mcp config --client claude|codex|cursor`.

Claude Code (`.mcp.json`):

```json
{
  "mcpServers": {
    "myrlet": {
      "command": "myrlet",
      "args": ["mcp"],
      "env": {
        "MYRLET_HUB_URL": "https://hub.example.com",
        "MYRLET_HOME": "/var/lib/myrlet-agent"
      }
    }
  }
}
```

Codex (`~/.codex/config.toml`):

```toml
[mcp_servers.myrlet]
command = "myrlet"
args = ["mcp"]
env = { MYRLET_HUB_URL = "https://hub.example.com", MYRLET_HOME = "/var/lib/myrlet-agent" }
```

DeepSeek Harness (`dsh`): register a stdio MCP server in the installed `dsh` version's MCP configuration with command `myrlet` and argument `mcp`; where it accepts the common server object, use the same `command`/`args`/`env` shape as above, for example:

```json
{
  "mcpServers": {
    "myrlet": {
      "command": "myrlet",
      "args": ["mcp"],
      "env": {
        "MYRLET_HUB_URL": "https://hub.example.com",
        "MYRLET_HOME": "/var/lib/myrlet-agent"
      }
    }
  }
}
```

OpenCode (`opencode.json`):

```json
{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "myrlet": {
      "type": "local",
      "command": ["myrlet", "mcp"],
      "enabled": true,
      "environment": {
        "MYRLET_HUB_URL": "https://hub.example.com",
        "MYRLET_HOME": "/var/lib/myrlet-agent"
      }
    }
  }
}
```

Verify the connection with the client's MCP tool list (`initialize`, `tools/list`), then call `myrlet_list_tasks` or `myrlet_stats`. All Task, Inbox, Space Chat, and coordinator Document permissions remain enforced by the Hub; an insufficient tier or missing Space grant comes back as the tool error text.

## Remote MCP and self-driven cloud bots

In addition to local `stdio` MCP and managed `worker` daemons, Myrlet is designed to coordinate **hosted cloud bots** (such as ChatGPT / OpenAI `dots`, Claude Cowork / Routines, and Grok Bot) alongside your local CLI harnesses:

- **As an Owner (coordination & approval)**: Connect a cloud AI client over HTTPS to the Hub's Remote MCP endpoint (`POST /mcp` with OAuth 2.1 Bearer authentication) to inspect Tasks, read or update Space Board and Memory documents, answer Inbox decisions, post Space Chat `@handle` handoffs, and submit new Tasks from web or mobile. Task submission requires `full`; the example below uses `light_actions` and cannot submit.
- **As a self-driven Pull-Worker (execution without a resident daemon)**: Cloud agents that run inside their own managed VMs or computer-use sandboxes do not need a resident `worker` process or custom Harness adapter. Using an approved Worker credential, they can claim eligible queued Tasks, report progress and deliverables, and settle Rounds directly via the Hub's HTTP API, Remote MCP Worker tools, or the single-binary `myrlet` CLI.
- **Wake-up patterns**:
  - *Persistent host:* run `worker` to receive claim hints over WSS. A separate coordinator can use `myrlet watch --until attention`; it is not a claim loop.
  - *Event-driven cloud bots* (such as Grok Bot or Claude Code Routines): wake the bot's inbound endpoint via Myrlet's unified **Standard Webhooks** notifications — either dynamic Remote MCP `events/subscribe` or static `hub.yaml` Outbound Webhooks — then let the bot read authoritative state and write back through Remote MCP or the CLI. Because push notifications are best-effort and not guaranteed across Hub restarts or outages, pair webhook wake-ups with a low-frequency periodic reconciliation (`myrlet_owner_brief`).
  - *Scheduled cloud-VM bots* (such as consumer OpenAI `dots` or Claude Cowork): use a lightweight recurring schedule to check for eligible Tasks or `@mention` handoffs via Remote MCP and exit cleanly when idle.
- **Cross-vendor collaboration**: Never wire point-to-point chats between bots. Use **Tasks & DAG dependencies** for deliverables and **Space Chat** for handoffs. The **Space Board** shows current work. **Space Memory** keeps lasting decisions.

### Remote MCP (Streamable HTTP)

The Hub can also serve MCP remotely at `https://hub.example.com/mcp` for clients that cannot launch a local process, such as ChatGPT Web/App Custom MCP Connectors. This is opt-in in `hub/hub.yaml` and adds no route surface while disabled:

```yaml
mcp:
  enabled: true
  mode: light_actions   # read_only (default) | light_actions | full
  oauth:
    issuer: https://id.example.com
    publicResourceUrl: https://hub.example.com
    audience: myrlet-mcp
    allowedSubjects: [your-subject]
    allowedEmails: [you@example.com]
```

`POST /mcp` then acts as an OAuth 2.1 protected resource: the Hub advertises `https://hub.example.com/.well-known/oauth-protected-resource` and answers an unauthenticated or invalid request with `401` plus `WWW-Authenticate: Bearer resource_metadata="..."`. JWT access tokens (`RS256`/`ES256`) must match the configured issuer, expiry, optional audience, and allowlist; keep at least one of `allowedSubjects` or `allowedEmails` non-empty. Keys are verified through the provider's OIDC discovery/JWKS (or an explicit `jwksUrl`) and cached only in memory; discovery/JWKS fetches require public addresses (plain HTTP loopback is allowed only for an explicit loopback literal or `localhost`), and a discovered `jwks_uri` must share the issuer origin. OAuth coordinators can use the tools permitted by `mcp.mode`, open `GET /mcp` for `notifications/message` hints and use `events/subscribe` for webhook callbacks. OAuth cannot claim Tasks. Its `initialize` result includes `instructions` directing clients to read `doc:space:<space>:memory` (standing operating contract) and `doc:space:<space>:board` (live state) before submitting Tasks or coordinating in a Space, and explicitly stating that all notifications and webhooks are best-effort hints requiring authoritative read-back before acting.

Only enable `mcp.allowAdminToken` on a trusted path. API `owner` can coordinate within the configured mode; `readonly` can observe, stream and call `events/list`, but cannot mutate or subscribe. For both transports, match batch replies by ID. On a response limit, distinguish executed requests from skipped ones; read back state before retrying. See [MCP limits and write recovery](../architecture/hub-api.md#mcp-limits-and-write-recovery).

For **ChatGPT Custom MCP Connectors** with **Pocket ID**, Pocket ID supports pre-registered OAuth clients but not Dynamic Client Registration, so add a client in Pocket ID manually using the callback URL ChatGPT displays for the connector, then enter that client ID and secret in ChatGPT's connector authentication settings. Serve the Hub (or its reverse proxy) over HTTPS and forward both `/mcp` and `/.well-known/oauth-protected-resource`; set `publicResourceUrl` to the public Hub origin.

### Pull-Worker execution without a daemon (CLI and MCP)

Use an approved Worker credential in `$MYRLET_HOME/worker/credentials.json` bound to `MYRLET_HUB_URL`, with `collaborate` on the Space. Use a dedicated Pull home, not a stopped daemon’s records. No live WSS connection or competing Worker lock may be present. For a fresh claim:

```bash
myrlet --json claim --capability shell
# Stop on null or replay. For a NEW claim only, substitute the returned taskId.
task_id='<task-id>'
# After doing the work, write rounds/1/progress.json and result.md under the Task directory.
myrlet --json progress "$task_id"
myrlet --json result "$task_id"
myrlet --json attach "$task_id" ./report.txt
myrlet --json link "$task_id" https://example.com/pr/1 --title PR
myrlet --json finish "$task_id"
```

`claim` without an ID selects the next eligible Task or returns JSON `null`. A busy Slot can replay the same unreleased claim. Only a fresh start opens Round 1. Compare `myrlet show <task-id>` and the local record before continuing: `settle --idle` keeps the claim but leaves no open Round. Do not restart the work or invent another Begin after a lost ACK. Retry the same lifecycle operation to replay pending reports. `fail --diagnostic` supplies a diagnostic only for zero-Round termination.

The same lifecycle is exposed as MCP tools in both `myrlet mcp` and the opt-in Hub Remote MCP endpoint: `myrlet_claim_task`, `myrlet_report_progress`, `myrlet_report_result`, `myrlet_register_link`, and `myrlet_settle_task` (`outcome: "idle" | "finished" | "failed"`). On Hub `/mcp`, these tools are visible only to an authenticated Worker credential and still obey `mcp.mode` (`light_actions` exposes progress/result/link; `full` also exposes claim/settle); Admin and OAuth callers never see Worker-execution tools, and Worker credentials never see the Admin/OAuth catalog. `myrlet_report_progress` requires the inline `progress` step array on both MCP transports; use the CLI `myrlet progress` command to sync a local `progress.json`. Progress steps use the canonical `progress.json` field names (`index`, `title`, `status`, `estimateMin`, optional `detail`/`startedAtMs`/`endedAtMs`). For `myrlet_report_result`, send explicit `text`; use `round_number` only for Round output. Omitted text can read local `result.md` on stdio, and `clear` is not a portable Round deletion.

## Minimal operating rules

- One Task carries one goal in `prompt`; reusable instructions belong to the scoped Prompts and are captured at claim, not copied into every Task. Edit a Prompt with `myrlet update prompt:<id> --file <file>` (Admin credential required) and confirm with `myrlet show prompt:<id>`; a claimed Task keeps its snapshot, so send a rule change intended for a live Task by `append`. Independent named keys such as `review` may be read explicitly with `myrlet show prompt:review` and included in a submitted prompt when the Owner chooses, but they are never captured or injected automatically. Ask execution Harnesses (in the Hub or Space Prompt) to write exact file coordinates, branch/commit references, and conclusions in `result.md` and register patches or files with `myrlet attach` so follow-up work starts fast in a fresh Session. See [Scoped Prompts and Context](../architecture/context.md) and [Hub and Worker Management](hub-worker-management.md).
- Keep the same Task and claim across Rounds; do not create a new Task for each review/fix pass or add cyclic dependency edges between cooperating Tasks. Use `spaceId` to group related Tasks; a Space is logical grouping, not a filesystem or execution sandbox. See [Spaces](../architecture/spaces.md).
- Close a development Task once its pull request is approved with green CI, or merged; close superseded Tasks and keep exactly one standing review Task on the review Worker so Slots stay free. Check free Slots before submitting.
- Treat Progress and Activity as observations. Consumers never predict remaining time from step estimates or prior durations, and never infer a Task-wide completion percentage from unknown future work.
- Keep decisions about dependency changes, cancellation, retries, and Round boundaries in the Agent, not in the Hub.
- If the maintainer asks for something the CLI cannot do (for example `pause` on an unsupported Executor or an older Claude Code version without the required capabilities), say so before choosing a substitute.

## Owner quickstart: one short prompt in any Harness

This guide shows how a Harness-agnostic Owner Agent uses `myrlet owner brief` with each Space's `doc:space:<id>:memory` and `doc:space:<id>:board` to coordinate across Spaces from Claude Code, Codex, Pi, ACP, or a ChatGPT Web Remote MCP client. Use an Owner-tier Worker credential for the CLI or stdio MCP, and an Admin token or OAuth-authenticated Admin session for Remote MCP; exact syntax lives in the [CLI reference](../../skills/myrlet/references/cli.md), permissions in [Authorization](../architecture/authorization.md), and wire behavior in [Hub API](../architecture/hub-api.md).

### Read the brief

Run one read-only command to gather the current cross-Space snapshot:

```bash
myrlet --json owner brief
```

The brief returns online and offline Workers with slot usage, active/queued/held/idle/failed Tasks grouped by Space, pending unanswered Inbox decisions, recent `@owner`/`@admin` Space Chat messages, and pointers (`id`, `revision`, `updatedAtMs`) to every Space's `doc:space:<id>:memory` and `doc:space:<id>:board`. It reuses existing Hub read models and adds no runtime, SDK dependency, database table, or HTTP route.

Read the pointed-to coordinator Documents before acting so the Space operating contract and live board shape your decisions:

```bash
myrlet show 'doc:space:<id>:memory'
myrlet show 'doc:space:<id>:board'
```

The same operations are available through stdio and Remote MCP as `myrlet_owner_brief`, `myrlet_show_doc`, `myrlet_update_doc`, `myrlet_answer_message`, and `myrlet_watch_attention`. On Remote MCP, `myrlet_owner_brief` is read-only and exposed in every mode (`read_only`, `light_actions`, and `full`) to Admin/OAuth callers only; a Worker bearer, including an Owner-tier Worker credential, sees only Worker-execution tools there and must use the CLI or stdio MCP for the full Owner brief.

### 30-line Owner prompt

Paste this prompt into any Harness; replace `<space-id>` with a Space ID from the brief when scoping a wait.

```text
You are the cross-Space Owner Agent for this Myrlet Hub.
You coordinate work; Harnesses and Workers execute it.
Never implement, review code, merge, or deploy work yourself.

Each turn, first read the current operating contract:
1. Run `myrlet --json owner brief`.
2. Read every Space's `doc:space:<id>:memory` named by the brief.
3. Read every Space's `doc:space:<id>:board` named by the brief.

Use the brief as your only fleet overview:
- Workers: online/offline and slot usage.
- Tasks: active/queued/held/idle/failed grouped by Space.
- `pendingInboxDecisions`: unanswered decisions needing action.
- `recentOwnerMentions`: recent `@owner`/`@admin` Space Chat messages.
- Space Memory/Board pointers with id, revision, and updatedAtMs.

Act in this order and keep decisions in your own session:
1. Answer pending Inbox decisions with `myrlet answer message:<id>`.
2. Inspect `@owner` mentions and route work through Tasks or Space Chat.
3. Before `submit` or `import`, choose `auto` for one-time audits and reports. Override Role defaults as needed.
   Use `manual` only for further input in the same Session. Decide who will close it and when.
4. Submit or adjust Tasks only when needed. Link blockers in Results or messages.
5. On meaningful changes, replace the Space Board snapshot of work, blockers and next steps. Never append a log.
   Keep lasting decisions in Memory. Use the revision read as `expectedRevision` and reconcile conflicts.

To wait until a `manual` Task can accept new input, use `myrlet --json watch <task-id> --until idle --timeout 300`.
For escalations, use `myrlet --json watch --until attention --space <space-id> --timeout 300`.
Ordinary `idle` does not wake `--until attention`. Keep peer handoffs in Space Chat.

Treat every notification (watch, SSE, MCP `notifications/message`, or webhook) as a best-effort
hint only — delivery is not guaranteed and state may have moved on. Always re-read `owner brief`,
`show`, or `list` to verify authoritative state before acting.
Verify the Task Result before reporting success. `finished` only means execution ended.
```

### Maintain the Space Board

Help the next coordinator see who is doing what, which decisions need attention and who acts next. At handoff or recovery, check the Space's Tasks, latest Rounds, Workers and pending decisions. If the brief is truncated, page through the relevant lists or label the snapshot as partial. Include only decisions you can tie to this Space.

Start with this Markdown template. Add or remove rows as needed. Say when there is no outstanding work.

```markdown
# <Space> overview

- Decisions needed · <question, decision maker and impact, or none>
- Capacity · <online Workers and occupied/total slots>

| Work / Task ID | Responsible party | Current state | Blocker or next step |
| --- | --- | --- | --- |
| <work and ID> | <Worker or unclaimed> | <Task status and latest Round> | <who acts next and how> |

- Standing by · <standing Tasks ready for input>
- Latest delivery · <links to Results from the latest batch and any outstanding checks>
```

Keep one row per outstanding item. Update rows in place and remove obsolete handoffs and resolved blockers. Link to Results for evidence. Leave the timeline in Space Chat and Task records. Skip the write if only the time changed.

Save the whole snapshot with the Board revision you read as `--expected-revision`. On conflict, reread the Board and live state, preserve still-relevant notes from other coordinators and rebuild the snapshot. Read it back to verify each Task shows only its current state. See [Coordinator Documents](../architecture/collaboration.md#coordinator-only-memory-and-space-board) and the [CLI reference](../../skills/myrlet/references/cli.md).

### Operating notes

- Answer each pending decision from the brief with `myrlet answer message:<id> --choice-id <id>` or `--text <text>`, then inspect `appendResult`; a recorded answer never proves the Task acted on it.
- Use `myrlet --json watch --until attention --space <space-id> --timeout 300` to block on high-signal Owner events without waking for routine peer handoffs.
- Pending Inbox scanning is bounded; if `pendingInboxDecisionsTruncated` is true, continue older rows with `myrlet owner brief --inbox-cursor <pendingInboxDecisionsNextCursor>` or MCP `inbox_cursor` instead of assuming the list is complete.
- Recent Space Chat mention scanning is independently bounded; if `recentOwnerMentionsTruncated` is true, continue older rows with `myrlet owner brief --mentions-cursor <recentOwnerMentionsNextCursor>` or MCP `mentions_cursor` instead of assuming the list is complete.
- For broader context, read the [Owner Agent Guide](agent-integration.md) and exact command syntax in the [CLI reference](../../skills/myrlet/references/cli.md).

### Verify

Run `myrlet --json owner brief` and confirm it lists the expected Workers, Tasks per Space, pending decisions, recent mentions, and current document pointers. A Worker-tier credential or missing Space grant receives the Hub's existing authorization error instead of data.
