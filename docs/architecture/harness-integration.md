# Harness Integration

Myrlet integrates with Harnesses without modifying, forking, hooking, or sandboxing them. The explicit no-sandbox boundary and untrusted-input handling are owned by [Security](authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox).

## Non-Invasive Adapters

Adapters are thin, non-invasive bridges over existing Harness interfaces (preference order: native SDK/API → native event callbacks → CLI / structured output → external process bridge). Initial targets are **Claude Code**, **Codex**, **Pi**, a generic **ACP** (Agent Client Protocol) adapter for any compatible agent, and plain **Process**.

- **Minimal Adapter contract**: retain `submit(request)` and `cancel(execution_ref)`, plus one `control(execution_ref, request)` for the live `append`, `interrupt`, and `close` operations of [Interactive execution](#interactive-execution). Every claimed Harness-backed Task launches a fresh native Session in its private per-Task directory. Keep provider protocol details inside adapters. Do not add cross-Task Session discovery or restore, speculative capability discovery, generic reconciliation, reattachment APIs, or pause/resume state machines. Unsupported operations remain explicit.
- **Zero intrusion**: Never patch/fork a Harness, inject hooks/extensions/MCP servers, rewrite repo files (`AGENTS.md`, `CLAUDE.md`, `.mcp.json`), or restore, resume, migrate, or manage Harness Sessions, Workspaces, or Provider Credentials. Native Session IDs are observations from structured output.
- **End detection & cancellation**: Worker observes the end of local handling and reports ordered lifecycle transitions over HTTP, ending with `finish` only after explicit settlement and without judging success or failure. `cancel(execution_ref)` signals the process group / native interrupt and relays what the backend answered without claiming physical termination of external side effects.

## Interactive execution

The supported production Harnesses use native headless bidirectional interfaces rather than a terminal UI: Pi RPC (`pi --mode rpc`), Claude Code bidirectional Stream JSON (`claude -p --input-format stream-json --output-format stream-json`), Codex App Server (`codex app-server`), and the generic ACP executor speaking stdio newline-delimited JSON-RPC 2.0 to the agent invocation configured by the operator. The Worker launches each Task with its working directory set to the private per-Task directory and keeps the child's stdin as the native control pipe for the whole logical handling; stdout still goes straight to `events.jsonl`, and the Adapter follows that file for protocol responses and turn events. The plain Process executor remains non-interactive. Preserve the existing unrestricted launch policy and external isolation; do not change permissions or Harness configuration to manufacture a capability.

The generic `acp` Executor launches its configured `path` and `args` (for example `dsh --profile acp` or `opencode acp`) in the Task directory. `initialize` validates `protocolVersion` and records `agentCapabilities.loadSession`; `session/new` opens the Task's Session, and a requested `execution.preferredModel` is sent unchanged through `session/set_model` on that Session. The startup prompt and each Idle Append are `session/prompt` turns. When the agent advertises `loadSession`, a later Round reuses the saved `sessionId` with `session/load` before its `session/prompt` in the same live process; otherwise the still-live Session receives `session/prompt` directly. A staged `session/load` write never acknowledges an Idle Append; only the actual `session/prompt` write does, and a rejected or unanswered load is rejected/uncertain. Replayed `session/update` history from `session/load` is excluded from Activity and run facts, including across checkpoint restore. `session/update` notifications carry assistant text, reasoning and `tool_call` / `tool_call_update` observations into Activity; only actual execution updates with the current `sessionId` open a Round, metadata updates (`available_commands_update`, `current_mode_update`, `plan`) do not, and missing or empty `stopReason` never manufactures completion. ACP tool input is projected through a per-kind safe allowlist that recursively drops nested file bodies and patch text, and streaming text stays bounded. ACP has no Steer, so Append while a turn is active answers `unsupported (notSupported)` without a native write. Pause sends the `session/cancel` notification, and the `session/prompt` response whose `stopReason` is `cancelled` settles the Round as `interrupted` while retaining the live process and Session. A normal `session/prompt` response settles the Round as `idle`; a prompt error before any Activity reports the rejected input, and an abnormal exit or broken control follows the existing `terminated` and Close paths. Agent-initiated permission, filesystem and terminal requests are declined or cancelled because Myrlet has no interactive user.

- **Append / Steer** uses the Harness-native Steer while a native turn is active, as shown in the capability matrix. There is no delivery-mode choice, and neither the Worker nor the Hub buffers, replays, or deliberately downgrades a running Steer to a later turn. Claude Code's native stream-json `priority: "next"` queue is the one explicit Harness exception: if the active turn ends before it consumes the message, the Harness starts the next native turn in the same Session and the same open Round; this is native queue continuation, not a Worker fallback or a new Round boundary. Acceptance (the Harness accepted the native Steer request) is distinct from consumption (native evidence that a native turn took the input): accepted guarantees only native acceptance, never active-turn consumption or that a new Round started, and for Claude Code a client cannot know from `accepted` alone whether the active turn or the next native turn in that same Round will consume it. The Worker tracks accepted unconsumed steers so the Round cannot settle while they remain, and never treats an ended turn as a successful injection. Reject an unsupported or refused Steer immediately; a rejected native Steer never becomes a new prompt. Pi sends its `steer` RPC; Claude Code sends an ordinary stream-json `user` message with `priority: "next"` and a UUID correlated through `command_lifecycle`; Codex sends `turn/steer` with `expectedTurnId`. A Pi stale queue entry is withdrawn; a Codex Steer whose target turn ended is never accepted as injected. From settled Idle, Append starts a new native turn and Round using the existing prompt command and Session/Thread.
- **Interrupt / Pause** stops the active native turn while preserving the same live Harness Session and Worker execution. Pi withdraws its pending native queue before issuing its native abort; Codex App Server uses `turn/interrupt`; Claude Code uses the stream-json `control_request` `{subtype:"interrupt", cancel_queued:true}` and requires the CLI to advertise `interrupt_receipt_v1` and `interrupt_cancel_queued_v1` (and a correlated interrupt receipt with empty `still_queued` whose `cancelled` list withdraws accepted queued steers). Claude interrupt success also requires the native `result` terminal evidence with `terminal_reason` starting `aborted`, in addition to the receipt. Older Claude Code versions without those capabilities report `unsupported (notSupported)`. The plain Process executor is unsupported. Never substitute `SIGINT`, `SIGKILL`, stdin closure, or ProcessRunner cancellation for native interruption. The Worker waits for explicit native evidence that the active turn ended by interruption, then durably settles the Round as `interrupted` and waits for the Hub Lifecycle receipt before acknowledging success. If the turn completes normally first, preserve its actual ending. For Pi and Codex, if interruption cannot be confirmed within the existing native-control bound, report `uncertain` and preserve the live execution; do not escalate to process termination. Claude Code is the explicit fail-closed exception required by Architecture Change #346: a missing, malformed, rejected, or timed-out interrupt receipt (or any unconfirmed receipt with pending queued input) is never accepted as withdrawal, keeps control unavailable, and converges through the ordinary Graceful Close path rather than releasing Interrupted Idle or substituting a signal.
- **Interrupted idle continuation**: a confirmed Interrupt returns the Task to `idle` while retaining its claim, Slot, process, control pipe and native Session. The next explicit Append starts a new Round in that same Session, including for an `auto` Task. After that Round, ordinary `auto` / `manual` completion behavior resumes.
- **No pending user-input wait**: Native user-input request/response remains unsupported. An assistant text question is not a hold request. No execution parks a Slot waiting for an outstanding native user-input response. Manual completion waits only between turns with no active or pending work and usable control, for a new explicit Append. Major direction changes may still use Cancel and a new Task with explicit context.
- **Settlement**: The Worker observes the native terminal record (Codex `turn/completed`, Claude `result`, Pi `agent_settled`, ACP `session/prompt` response `stopReason`). Retain the existing drain rules for accepted Steers, pending native queues, and Claude Code's queued Steer continuation; an intermediate turn end is insufficient. A Round is a deliverable checkpoint: it settles only after the native foreground turn has completed and no explicitly tracked child agent remains active. The gate is intentionally minimal. Claude Code tracks only explicitly identified Agent/Subagent work when native task events provide a stable task identity and parent/child relationship; ordinary background Bash (`local_bash`), servers, tests, tail/watch/monitoring and generic background-task notifications do not gate settlement, and foreground tasks are excluded. The Claude Code `background_tasks_changed` live set is authoritative once received; per-task `task_started`/`task_notification` edges are pre-snapshot fallback only and never overwrite a newer snapshot or resurrect a removed child. Codex tracks managed child threads only when native collaboration events establish an explicit parent/child relationship from `collabAgentToolCall` `receiverThreadIds`/`agentsStates`; it does not wait for ordinary background terminals or use experimental background-terminal APIs, and terminal child state is monotonic against stale `agentsStates=running` observations, while an explicit `resumeAgent` or fresh child `turn/started` evidence reopens activity on that child thread. A Codex child that finishes without waking the parent drains once and never enters the parent Round Result or Usage. Pi requires only foreground-turn completion unless a supported native child-agent relationship is added in a future integration; no synthetic child tracking is added. Ordinary background shell commands, long-running servers/services, tail/watch/log monitors and other ordinary asynchronous processes do not block settlement; do not introduce a process taxonomy, process scanner, readiness inference, quiescence timer, general background-task snapshot drain, or generic process manager. No idle timer is invented for an active tracked child: long-lived child work is bounded by the whole-execution timeout, graceful Close, or Cancel. Pause/Interrupt and Close retain their existing independent control contracts and are not expanded into process-drain barriers for this settlement rule. When no turn or pending accepted work remains and the control channel is usable, the serialized driver settles the open Round and reports `settle` with reason `idle`; ordinary `auto` settlement then starts closing while `manual` becomes Task `idle` unless Close has been accepted. A native Interrupt is a distinct terminal event: it settles with reason `interrupted` and MUST leave the Task `idle` under both `auto` and `manual`, retaining the live execution, Slot, control pipe and Harness Session. It MUST NOT enter the automatic Graceful Close path. Only a subsequent Round that ends normally is subject to the Task's ordinary completion policy. Native settlement is not Task success. A rejected native prompt that never started a turn (including the first prompt and a subsequent Append prompt) reports `rejected` and creates no Round: apply the existing pending-work drain rules and, if the driver/control channel is usable, allow manual idle without automatically closing solely because of the rejection. Auto retains existing settlement/closing behavior. A broken or unusable control channel follows existing termination, never idle. Idle describes availability for new input, not completion of any work. An unresolved prompt — no response, no turn-start record and no settlement — is never treated as settlement or replayed; after the [native reconcile bound](storage.md#fixed-constants) elapses it ends the execution through the ordinary close path, so a Task with no whole-execution timeout still converges. A turn that native evidence established is unaffected by that bound and ends on its own settlement or the whole-execution timeout.
- **Idle continuation**: Retain the same driver, stdin pipe, process group, execution reference, native Session, Task directory and Worker Slot. The existing serialized event loop continues listening to native records, commands, timers and process exit. Append from settled Idle starts a new turn and Round using the existing native prompt command and Session/Thread, with no repeated bootstrap. Running Append uses the native Steer; Interrupt is the explicit way to stop a turn while retaining the Session. No blocking wait tool, self-hold/self-close command, additional waiting process, poll-driven LLM call or injected hook.
- **Graceful Close**: Serialize Close, Append, settlement and closing in the existing per-execution state machine. Acceptance moves the Task to `closing` and rejects subsequent new appends even before stdin closes. Drain the active turn and previously accepted Steers or queued continuations under the ordinary rules, then close. A Close drains with status `closing` even when a pending prompt then begins a new Round; that Round is settled with reason `closed` and never with `idle`. An idle execution with no pending work closes immediately. Repeated Close does not reopen the execution or abandon accepted work. Cancel remains available throughout. The existing whole-execution timeout remains a hard bound, including drain; expiry stops accepting work and invokes existing timeout termination regardless of accepted messages. A Close reply acknowledges the request, not Finish. Explicit Close works under either interactive policy through the same implementation; default auto settlement remains unchanged.
- **End of handling**: Reuse the existing closing path: close native stdin, wait the bounded close grace, terminate the group through the existing ProcessRunner if necessary, confirm the original process group is gone, drain Activity, settle any still-open Round, and report `finish`. Result, Deliverable, final raw archive and retention keep their existing reconciliation. `myrlet done` requests Result reconciliation, never Close or Finish. Cancellation, whole-execution timeout, unexpected exit, broken native control/stdout, shutdown and restart retain existing termination, fencing and uncertainty semantics. Manual policy cannot keep an unusable execution alive. A Hub disconnect alone is not execution end. Never silently resubmit outstanding work.

Implementation verification covers first-prompt rejection, ordinary settlement, subsequent-prompt rejection, and broken control separately in Machine/runtime tests; it asserts idle availability without invented run completion, unchanged default auto settlement, explicit Close under auto and manual, and expiry of the original timeout during idle and graceful drain without premature Finish or Slot release.

The [live control boundary](worker-protocol.md#live-harness-control) governs control transport; the [Slot release and recovery rules](worker-protocol.md#restart-recovery) govern crash cleanup.

### Capability matrix

These are the supported native interfaces. Real-provider acceptance is opt-in as described in [verification](../contributing/verification.md#real-harness-acceptance).

| Capability | Pi (RPC) | Claude Code (Stream JSON) | Codex (App Server) | ACP (JSON-RPC 2.0) |
| --- | --- | --- | --- | --- |
| Append, Steer while active | `steer` | stream-json `user` with `priority: "next"` and UUID | `turn/steer` with `expectedTurnId` | `unsupported (notSupported)` |
| Interrupt active turn | native abort after withdrawing queued input | `control_request` `interrupt` `{cancel_queued:true}` + receipt + `aborted*` result | `turn/interrupt` | `session/cancel` notification; `cancelled` prompt result |
| Append from settled Idle | `prompt` | next stream-json `user` message | `turn/start` on the existing thread | `session/load` then `session/prompt` when `loadSession` is advertised; otherwise `session/prompt` on the live Session |
| Append after Worker restart | lost | lost | lost | lost |

## Rounds

A **Round** is one durable child record of a Task and owns a single contiguous interval of actual work, its Progress, its Result and optional Usage. Numbers are Task-local, positive, monotonic and start at 1; at most one Round is open per Task. A Task is the unit of work, a Round is the unit of interaction, and Idle is outside any Round. A Round is not separately scheduled, claimed, or addressed by a mutation API.

- **Two successive Rounds are separated by a real Worker-observed Idle boundary.** Idle is not a syntactic gap, timeout, Progress value, heartbeat sample, or missing event. A new Round begins only on actual execution evidence; the serialized per-execution driver decides both genuine begin and genuine idle. A rejected input that never executed creates no Round.
- **Genuine begin**: the driver reports `begin` with the new `roundNumber` (and the correlated `requestId` when an idle append started it). Running Append/Steer operations without an intervening Idle stay inside the same Round. Interrupt explicitly settles the active Round as `interrupted`.
- **Genuine idle**: the driver reports `settle` with reason `idle` only after the Settlement gate above is satisfied (the native foreground turn completed, no explicitly tracked child agent remains active, and no accepted Steer or pending native continuation remains) and the execution is observed idle. Only this ordinary `idle` settlement may trigger automatic `closing` for an `auto` Task. A native Interrupt is a separate terminal event and reports `settle` with reason `interrupted`, not `idle`; it MUST remain `idle` under both completion policies and MUST NOT trigger Graceful Close. The live execution and Session remain available for a later Append. Close drains accepted work with status `closing` and settles with reason `closed` even if a pending prompt then begins a new Round.
- **Termination reasons**: a Round settles with one of `idle`, `interrupted`, `closed`, `terminated`, `cancelled`, `timeout`. An execution that conclusively terminates reports the corresponding reason and then `finish`. A `terminated` settlement moves the Task to terminal `failed` (never `finished` and never satisfying `depends_on: finished`); absence of a `finish` after `terminated` leaves the claim protected. Cancellation is terminal immediately, while cancelling live work retains its unreleased claim until a confirmed `finish`.
- **Zero rounds**: a failed or rejected launch may leave a Task with no Round. That is a valid outcome, not an invented empty Round. A launch that fails to spawn or exits abnormally before Round 1 opens reports a zero-round `terminated` lifecycle event carrying the bounded readable stderr diagnostic and enters terminal `failed`; a started process's outcome follows the Runner's authoritative end reason and exit status, so a clean exit 0 or timeout is not turned into `failed`, and an ordinary manual no-start rejection reports `rejected` and opens no Round.
- **Multiple native turns**: several native turns may occur inside one Round; a single native turn end never settles a Round. A Round settles only on driver-observed idle or conclusive end.
- **Round Result**: the last complete assistant message or real output of that Round, captured at the serialized boundary from actual observed native output, never sampled later from a moving tail. It may be null when no complete output exists. A non-Harness Worker uses its actual final output; Myrlet never fabricates an Assistant Message. Store the text independently on the Round through the Round-owned report, never by referencing an Activity row. Late Activity cannot change the Round Result.
- **Round Progress, Usage, and tool metrics**: Progress is the one latest Round-local step snapshot; step indices are Round-local. Usage is normalized per Round when attributable; an unknown value is absent, never zero. Tool metrics are the observed completed tool-call duration sum (clamped to the Round duration), completed call count, and completed error count; an unknown metric is absent, never zero. Retention of run facts is independent of Usage and tool metrics.
- **Task Result is separate**: the Task-wide Markdown Result is maintained through `result.md` and may be appended or replaced across Rounds. A Round Result is never carried into the next Round and never becomes the Task Result automatically. There is no whole-Task synthesis, Summary deliverable, or per-Round Result history table.

The wire contract for ordered lifecycle reports, Round Result/Usage reporting, Round reads, and their receipts is owned by [Hub API — Worker reporting](hub-api.md#worker-lifecycle-progress-result-activity-deliverable-and-archive-reporting-http) and [Hub API — Round reads](hub-api.md#round-reads). The Worker-local durable FIFO, local Round resolution, and restart behavior are owned by [Storage — Worker per-Task directory](storage.md#worker-per-task-directory-and-taskjson) and [Worker protocol](worker-protocol.md).

## Startup Prompt

The Worker passes its configured Hub URL and optional absolute CA bundle path to each launched Harness through `MYRLET_HUB_URL` and `MYRLET_HUB_CA_FILE`, and sets `MYRLET_CREDENTIAL_MODE=worker` so Myrlet CLI calls select only the launching Worker's credential for that Hub. It does not change provider trust settings or inject credentials, and it removes `MYRLET_ADMIN_TOKEN` from the inherited environment. The mode selects an identity; it is not credential isolation within one OS account. See [configuration](storage.md#environment-variables).

All adapters share one startup-prompt builder and pass its byte-stable output unchanged to every Executor kind. It is the only Myrlet-authored instruction injected at launch: exactly one sentence naming the mandatory Context command with the registered Task ID substituted.

```text
Run myrlet context <task-id>.
```

No Prompt text, Task prompt, reporting rule, source-Task continuation, retry note, or other adapter-authored instruction is inlined. [`myrlet context`](context.md#context) returns the complete reusable guidance from the three claim-snapshotted scoped Prompts plus the submitted Task and its runtime facts in one local call. A replayed claim or Worker restart cannot change them. Append remains explicit user/Owner input and is never synthesized by Myrlet.

The bootstrap is per Task: every claimed Harness-backed Task starts a fresh native Session and receives its startup prompt once. Appended or steered turns of the same Task do not repeat the bootstrap. One mandatory tool call is the design target, not a guarantee of model compliance; acceptance inspects the actual Harness Activity. A `sourceTaskId` remains Task metadata in the definition; the Worker does not turn it into a second launch prompt.

### Prompt visibility and size

The startup prompt is passed to the Harness but is **not** an Activity item: the submitted Task prompt already lives on the Task, and the exact Harness stdout, including the Context command output, is preserved independently in the [Task archive](#raw-task-archive). Prompt content is execution context and must not contain secrets or credentials. The Context budget and the measured Harness inline limits are owned by [Scoped Prompts and Context](context.md#claim-snapshot).

### Task section runtime facts

The Context's Task section ends with `## Execution facts`: the absolute Task directory, the current Round's Progress file path, and the Task-wide Result file path for this execution. These facts come from the Worker and never depend on a Prompt. The section contains no behavioral instruction, Progress wording, Deliverable command, or `done` command.

Structured Task fields (`input`, `expectedOutput`, `externalReferences`, `metadata`) appear exactly as stored, as pretty-printed JSON or a list; the Worker never invents execution semantics for them. The submitted Task prompt and acceptance criteria remain verbatim.

## Shipped Hub Prompt

A fresh installation seeds an ordinary, editable Hub Prompt before its first claim. It teaches Progress reporting, synchronization, Result and Deliverable handoff, and completion using the Task runtime facts rather than per-Task paths. It also tells the Harness to follow a later instruction that changes the goal, scope, rules, or output format, to finish and use work it intends to deliver before ending a turn, to treat a settled Round and Result as final even while ordinary background processes continue, and to stay within the Task's authority boundaries. The exact initialization, empty-scope, edit, clear, and existing-install rules are owned by [Scoped Prompts and Context](context.md#hub-default-and-empty-scopes). Changing that policy is an ordinary Hub Prompt edit and does not require rebuilding a Worker.

The shipped policy requires a truthful initial Progress report and an update when a step or estimate changes; a short Task may have one step. Missing Progress remains an observation. It never changes Task state, creates a failure verdict, or owns a liveness timer.

## Progress and Result Files

The Worker creates `worker/tasks/<taskId>/` (`0700`) before launch and owns `task.json`. The Harness inherits the operator's umask; Myrlet does not change it. The Harness writes its own `rounds/<number>/progress.json` for the current Round and one Task-wide `result.md`, with mode `0600`, including private temporary files before atomic replacement; its stdout is captured into `events.jsonl` and its stderr into `stderr.log`. See [Storage — Data Root](storage.md#data-root-myrlet_home).

- **Progress file ownership**: The Harness writes `rounds/<number>/progress.json` as a Round-local [step snapshot](#progress-steps). The Task runtime facts give the current Round's path; the effective Hub Prompt supplies the reporting policy, format, and sync command. The Worker resolves the current Round safely, reads and validates the file, and reports it against that Round. A delayed write to an old Round's file can never be attributed to a newer Round.
- **Result file ownership**: Worker **never** creates, writes, or edits `result.md`. The Harness optionally writes one Task-wide UTF-8 Markdown Result (max 64 KiB per [Storage and configuration](storage.md#fixed-constants)); Worker polls it, classifies the reading, and reconciles only the Deliverable's Result part by content hash. A missing file is `Absent`; a whitespace-only file is `Empty`; either clears only that Result part. A symlinked, group/world-accessible, oversized, non-UTF-8, or partially written file is `Unreadable` and **never** clears it. Result sync is independent of Round settlement, Progress, Artifact uploads, Links, and Finish, and never invokes the Harness again. Finish reports observed end of handling without waiting for Result delivery; missing, unreadable, or temporarily unacknowledged Results do not block Finish. A final reconciliation attempt and subsequent fallback polling/restart replay continue independently. The complete Deliverable contract is owned by [Deliverables](deliverables.md).
- **`done` and end of handling**: The Harness may call `myrlet done <task-id>` as its last command; the signal is optional, repeatable, and idempotent. It requests Result reconciliation and reports that the Harness has finished its current work; it never requests Close or proves handling ended. Acknowledge the local command without cutting off its in-flight response. Apply [Interactive execution](#interactive-execution) for settlement and the existing Worker-observed process-group cleanup for safe Finish.

### Progress steps

The Harness writes one complete report to the current Round's `rounds/<number>/progress.json` whenever a step or that step's estimate changes. It retains the other steps of that Round in each write. The `progress` array holds that Round's execution plan; there is no whole-Task estimate or countdown. For example:

```json
{
  "progress": [
    {"index": 1, "title": "Build Worker", "status": "done", "estimateMin": 10, "startedAtMs": 1000},
    {"index": 2, "title": "Run tests", "status": "running", "detail": "Checking reconnect", "estimateMin": 5, "startedAtMs": 4000},
    {"index": 3, "title": "Review results", "status": "pending", "estimateMin": 2}
  ]
}
```

The Worker owns full Progress validation before sync: it parses the bounded document, requires a
`progress` array, and validates each step with the canonical `protocol::ProgressFileDocument` rules —
a unique positive `index`, a nonblank `title`, one of `pending`, `running`, `blocked`, `done`, or `skipped`, and a positive `estimateMin`
for every step; `detail` and actual timestamps are optional. Apply the
[file and normalized report limits](storage.md#fixed-constants).

`estimateMin` is a planned duration in minutes, never a deadline, Unix timestamp, or whole-Task
countdown; a later complete report may revise it. `startedAtMs` and `endedAtMs` are actual
observations in nonnegative Unix milliseconds that the Harness supplies; the Worker validates and
preserves them without synthesizing or deriving either value, and `endedAtMs` must not precede
`startedAtMs`. A missing end stays absent.

Reject a partial, missing, malformed, or oversized report without replacing the latest accepted
snapshot. A complete report with `"progress": []` is valid, even after a non-empty report; a missing
file or `null` array never clears Progress. Validation checks each snapshot independently, with no
sequential transition rules.

The Harness is the sole writer and keeps `index` stable across writes; several steps may run
concurrently. Readers order steps by index. The Worker only reads, validates, and forwards the
complete snapshot.

For change detection the Worker compares all known step fields in index order, including `estimateMin` and the Harness-supplied actual timestamps. Formatting, JSON member order, unknown fields and input array order have no effect. A report changing only a step's estimate is forwarded. The explicit [local sync request](worker-protocol.md#progress-sync) triggers reconciliation; periodic polling provides a fallback. A missed notification can be recovered from the latest valid file.

Within one Round, and across steered turns that do not cross an Idle boundary, Progress is **one cumulative Round-local snapshot**. The Harness reads that Round's existing file, preserves existing steps and stable Round-local indices (particularly completed steps and their actual timestamps), revises unfinished steps where appropriate, and appends steps only when additional work warrants them. Each write is still the complete snapshot, bounded by the existing 64 KiB file and 16 KiB compact complete-report limits in [Storage](storage.md#fixed-constants); rejected oversized writes preserve the latest accepted snapshot. When a new Round begins, it uses its own `rounds/<number>/progress.json` and step indices restart as Round-local values; a new Round never inherits or rewrites the previous Round's steps. No automatic truncation or compaction engine. No new step is required merely because a message arrived. No per-message or per-turn groups, phases, delta API, history, merge engine or sequential transition checks. This is Harness guidance, not an append-only validation rule. Progress is observational only: all-done, empty, missing or blocked Progress has no effect on Idle, Close, settlement, cancellation, dependency readiness or scheduling.

## Activity Capture

Myrlet shows what a Harness did by reading the Harness's own structured stdout. This is a read of native output, not an injection: there are no hooks, plugins, MCP servers, file injection, or extra LLM call.

### Launch and Isolation

There is exactly one permission mode, and it is unrestricted. Myrlet launches each supported Harness with its approvals and sandbox bypassed, because isolation comes from the VM or container the Worker runs in, not from the adapter.

- **Native launch**: use the headless interfaces defined in [Interactive execution](#interactive-execution). Pass the Task prompt through the native input channel. The adapter owns native initialization, request IDs, protocol framing and capability limitations.
- **Raw capture**: consume native stdout for protocol handling and write its exact bytes to `events.jsonl`; keep stderr in `stderr.log`. The control channel may be lost if the Worker crashes. Process identity alone does not prove reattachment; apply [Restart recovery](worker-protocol.md#restart-recovery).
- **Model selection**: pass `execution.preferredModel` unchanged through the native launch/session interface where supported. Without it, use the Harness default. The Worker never validates it against the operator-maintained `models` list, probes availability, or silently substitutes a model.
- **Isolation is external**: the Harness can reach everything the Worker user can, so **a Worker MUST run in an isolated VM or container**. Myrlet provides no sandbox itself; that boundary is owned by [Security — Non-Invasive Harness boundary](authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox).

### Activity Model

Activity is a best-effort display of observations from native stdout. The [wire item](hub-api.md#activity-item) tags its own payload. Keep messages, Session and Agent boundaries, settled observations, Turn boundaries with substantive state (a retry/abort flag or a non-success stop reason), bounded reasoning, generic named tool calls and results, native errors, and real (non-Assistant) final `output`. Plain per-LLM-step Turn `start`/`end` pairs are coalesced away at Worker emission and again by the Hub persistence guardrail so `task_activity` stays round-level instead of recording every native step. Tool call output previews are bounded to 4 KiB UTF-8 bytes with a UTF-8-safe head and tail plus an explicit truncation marker, `truncated: true`, and `originalBytes`; the Worker bounds them at emission and the Hub repeats the guardrail before persistence, including an 8 KiB whole-item serialized `payload_json` budget when escaping or non-output fields expand the row (falling back to one-marker re-shrink, marker-less output, or the canonical `omitted` placeholder as specified in [Storage — Fixed constants](storage.md#fixed-constants)). Items remain Task-scoped, with one monotonically allocated `seq` across all Rounds. `parentSeq` stays optional. Round provenance is optional and follows the rules below. Tool progress and completion update an existing identity where the native ID is known. Missing starts, gaps, duplicates and late updates are valid. An incomplete observation carries no verdict. Preserve full stdout separately.

Each item carries an optional native source `timestampMs` only when the Harness reports a reliable event time; missing or invalid values stay absent. The Hub independently assigns the first-receipt `receivedAtMs` on a new `(taskId, seq)`; the Worker never supplies or overrides it. Both observations are mutually independent of `seq` ordering, pagination and `durationMs`.

### Activity Round provenance

- `roundNumber` is an optional positive Task-local Round number, not a separate identity or lifecycle state. Absence means the source Round is not established, including observations outside a Round.
- The serialized execution driver is authoritative for actual Round boundaries. Activity may consume immutable provenance from that execution boundary in one direction only; it must not provide inputs to the driver or require the driver to wait for Activity. The boundary collector binds the Task ID and Round identity when created; Activity consumes that immutable context and never looks up whichever Round is open when an item is parsed or uploaded. Use exact native execution context or native correlation evidence tied to the actual boundary, not upload time, polling time, timestamps, sequence ranges, or the currently open Round. A byte span alone does not establish the origin of a delayed native event.
- Bind provenance to a logical item at first observation. Later tool progress, completion, omission placeholders and final incomplete updates preserve that item's original optional attribution. Persist the observed boundary offsets with the durable Round lifecycle observation, independently of any Activity upload or checkpoint, and reconstruct boundary collectors from that durable source on restart; pending item attribution remains in the Activity checkpoint. A restart or replay must not substitute the currently open Round. If origin cannot be proven, leave the item unattributed; do not discard an otherwise valid item merely because its Round is unknown.
- Provenance is observational. Missing boundary metadata, failed parsing, checkpoint failure, backlog, rejection or upload loss never delays, blocks or changes Begin, Settle, Finish, their ACKs, claim/Slot release or recovery. No Activity acknowledgement is required to publish a lifecycle fact. The raw archive remains exact and independent.
- Preserve the Task-global timeline and existing pagination. Clients may group loaded items by Round or show unattributed items; no new Round-specific Activity route or sequence is introduced.

### Source mapping

Claude pairs `tool_use`, `tool_progress` and `tool_result` by native ID. Pi pairs `tool_execution_*` and native tool messages. Codex uses item IDs within its thread. ACP accumulates `agent_message_chunk` / `agent_thought_chunk` updates and pairs `tool_call` with `tool_call_update` by `toolCallId`, mapping JSON-RPC errors to `error` items while keeping responses to handshake/control requests and Agent-initiated requests out of Activity; diff bodies are omitted and previews stay bounded. All four use `toolCall` including shell commands, reads and edits. Each adapter fills the optional normalized `category` while preserving the native `name`: `shell` for command execution, `read` for file reads and file search, `edit` for modifying paths, `write` for writing file contents, `mcp` for MCP server or resource tools, and `other` for any remaining or unclassified tool. ACP prefers its native `kind` and falls back to the tool title only when `kind` is absent or generic `other`; classification never inspects projected input or output, and an absent `category` means unknown. Omit file bodies and patch text from structured tool inputs. Keep only emitted non-redacted reasoning and provider-designated summaries. Signatures and encrypted blocks stay in the archive.

Source time is mapped from the native record itself: Pi message timestamps (retained across block updates and tool execution records), Claude Code record `timestamp` or `written_at` RFC 3339 values, and Codex item timing or notification `emittedAtMs`. An absent, malformed or negative value stays unknown rather than falling back to a Worker clock. When a Harness omits an explicit tool `durationMs`, a completed `toolCall` derives its duration from its native start/end event timestamps when both are known for the same tool identity; a completion-only observation or missing start never fabricates a zero duration, and a checkpoint-restored open tool keeps the observed start timestamp needed to derive a later completion duration.

### Run and Round Result sources

| Field | Claude Code | Codex | Pi | ACP |
| --- | --- | --- | --- | --- |
| Round Result | the last complete `result.result` of that Round | the last completed `agentMessage` of that Round | the last assistant message of that Round | accumulated `agent_message_chunk` assistant text of the answering turn |
| model | `system/init.model` | `thread` result / `thread/started` `model` (absent → `null`) | `get_state` model or assistant `message.model` | `session/new` or `session/load` result `models.currentModelId` (absent → `null`) |
| sessionId | `system/init.session_id` | `thread/start` `thread.id` / `thread/started` `thread.id` | `session.id` or `get_state.sessionId` | `session/new` or `session/load` result `sessionId`, or `session/update` `params.sessionId` |
| endOutcome | the final `result`'s `terminal_reason` and `is_error` (`completed`, `api_error` → `failed`, `aborted*` → `interrupted`) | the final `turn/completed` `turn.status` (`completed`, `failed`, `interrupted`) | `agent_settled` together with the final assistant `stopReason` of the same turn (`aborted: true` or `stopReason: "aborted"` → `interrupted`; `"error"` → `failed`; `"stop"` → `completed`; any other or absent `stopReason` → absent) | the final `session/prompt` response `stopReason` (`end_turn`, `max_tokens`, `max_turn_requests` → `completed`; `cancelled` → `interrupted`; `refusal` → `failed`; any other or absent → absent) |
| Round usage | sum of every `result.usage` in the Round (per-turn deltas) | sum of `thread/tokenUsage/updated.tokenUsage.last` in the Round (never `total`) | sum of assistant `message.usage` in the Round | ACP emits no normalized standard usage; absent, never zero |

### Run record and execution outcome

The run record carries **one optional `endOutcome`**: the adapter's observation of how the
final native Harness turn ended. It is a normalized native fact, not a Task verdict.

- **`completed`** — the final turn reached its ordinary native terminal state. It says
  nothing about correctness, tests, Deliverables, links, or Owner acceptance.
- **`failed`** — the final turn conclusively failed natively, for example exhausted provider
  retries or a terminal Harness error. The provider's own error text stays in the Activity
  `error` item; the shared protocol does not carry a provider error taxonomy.
- **`interrupted`** — the final turn ended through an explicit native interruption.
- **Absent** — no conclusive native ending is available. Absence means unknown, never
  success, and it is not a wire enum value.

Only the **last turn that actually ran** decides the outcome. A rejected prompt that never started a turn supplies no terminal-turn evidence and must not manufacture `completed`; with no conclusive executed turn the outcome is absent. A new turn (an appended Steer or Idle Append, another Claude `system/init`, a Codex `turn/started`, or a Pi `agent_start`)
voids the earlier turn's outcome until the new turn produces its own terminal record. A turn
that is still open or inconclusively ended when handling ends yields **absent**, and an
earlier `completed` turn is never inherited by it. Therefore:

- Intermediate failures — a provider retry that later succeeds, a nonzero tool-command exit,
  a failed native tool, or a reconnect that completes — never become the outcome.
- Multiple turns are reconciled by their terminal records; the last terminal turn wins.
- A final native failure survives a later clean process exit; a zero process exit does
  **not** prove a normal turn, and exit codes are never consulted.
- The outcome is derived from the native terminal record and durable stdout only. A Worker
  restart replays `events.jsonl`; a vanished process group or missing terminal record is
  unknown, never a guessed failure.

The Worker reports the outcome through the existing run-record upload **only after it has
observed handling end** (the same point the final Activity flush precedes Finish); while the
execution is live a later turn could still supersede it. Manual idle and graceful drain are still live handling; neither finalizes the run or archive. A **confirmed Myrlet cancellation**
(the Worker recorded a `confirmed` cancel answer before finalizing the run record) suppresses
`completed` — the control plane ended the execution, so an ordinary ending is not reported —
while a native `failed` or `interrupted` already observed stays conclusive. A cancellation the
Worker could not confirm did not provably end the execution, so the native observation stands.
A Harness that never started (startup failure) has no run outcome, and the plain Process
executor produces none. The outcome is observational: it never changes Task status, Finish,
cancellation, claim, Slot release, scheduling, retry, or Task-watch behavior.

### Token Normalization

- **`inputTokens`** always means non-cached input: Codex `last.inputTokens − last.cachedInputTokens`; Claude `input_tokens`; Pi `input`.
- **`cacheReadTokens`**: Claude `cache_read_input_tokens`, Codex `last.cachedInputTokens`, Pi `cacheRead`.
- **`cacheWriteTokens`**: Claude `cache_creation_input_tokens`, Codex `last.cacheWriteInputTokens`, Pi `cacheWrite`.
- **`reasoningTokens`**: Codex `last.reasoningOutputTokens` only. It is a detail subset of `outputTokens`, never an additional amount to add; a reader that derives a total uses `inputTokens + cacheReadTokens + cacheWriteTokens + outputTokens` and no second total counter is persisted.
- Any value a Harness does not emit stays `null`; an explicitly reported zero stays `0`.
- Across turns inside one Round, sum per-turn usage deltas: Claude `result.usage` and Codex `tokenUsage.last` are per-turn deltas (never sum Codex's cumulative `tokenUsage.total`), while Pi reports per-assistant-message usage. ACP has no normalized standard usage; any value it does not emit stays `null`. Usage is normalized per Round and reported through the Round-owned Result/Usage route (`POST /v1/worker/tasks/{taskId}/rounds/{number}/result`), never on `settle`; Task-level usage is derived from Rounds, never stored separately. A restart replays the accepted prefix from a fresh parser so the Round total is recomputed once rather than added to the persisted values.

### Tool metrics

Per-Round `toolDurationMs`, `toolCallCount`, and `toolErrorCount` are observational
attribution derived from the Harness's existing `toolCall` Activity observations: each
completed tool call counts once, `isError: true` counts as an error, and its native duration
(or native start/end timestamp difference) contributes to the observed duration sum. A tool
call whose duration is unknown still counts as a call and contributes nothing to the
duration. At Round settlement the Worker clamps `toolDurationMs` to the settled Round's
`endedAtMs - startedAtMs` so concurrent or overlapping tool calls never exceed the Round
duration. Unknown metrics are absent, never invented as zero; a Round whose observed byte
range was complete and had no completed tools reports observed zeroes, while an incomplete
range (an omitted oversized record, an older checkpoint without tool tracking, or bytes read
before the Round boundary was known) leaves metrics unknown and is excluded from latency
denominators. A completion keeps the immutable Round provenance assigned when its logical
`toolCall` item was first observed, even when the completion arrives after that Round settled
or the next Round began; the Worker reports any changed metrics with a newer Round-owned
observation stamp instead of moving them to the other Round. The metrics are reported through
the Round-owned Result/Usage route and persisted with the Round, never as Activity rows.

### Upload and Reads

Keep one observation window of up to 4 MiB of encoded items per active Task and send batches within the HTTP limit. A failed Activity observation may be dropped. Lifecycle transitions are not best-effort: they are persisted to the `task.json` FIFO in order before submission and replayed until ACKed. A restart resumes from the saved local byte offset with run facts, sequence allocation and known open correlation IDs. Never replay an accepted Activity prefix to fill gaps. At handling end make at most four Activity attempts within two seconds, then release the tracker. Round Result and normalized Usage are captured independently at the serialized execution boundary; tool metrics accumulate from completed `toolCall` Activity observations for closed Rounds whose observed byte range has been fully parsed, with the duration clamped to the Round duration. Both are reported through the Round-owned path. Missing or abandoned Activity leaves tool metrics unknown and never delays, blocks, or changes settlement, Finish, or Progress/Result; Progress and Task Result proceed independently.

Activity processing is not on the lifecycle path. Parsing, sequence assignment, checkpoint writes, and uploads are observational: their failure or unavailability cannot delay or block a proven `settle` or `finish`, including when no Round Result or Usage is available. A missing or incomplete final read cannot establish a final native outcome and never invents a Round Result. Late Activity follows the [provenance rules](#activity-round-provenance) and never changes settled Round facts. The Hub stores `receivedAtMs` only for a newly inserted `(taskId, seq)`; updates, retries, reconnects and restarts preserve it, and an identical replay remains a no-op.

### Raw Task Archive

The Worker preserves the **exact bytes** the Harness wrote to its stdout, independently of the Activity parser. Do not mix outbound commands or synthetic records into the archive. Keep output order and local process/turn correlation across the logical run; do not finalize on an intermediate turn before handling settles. Unknown event types, nested payloads, malformed lines, empty output, CRLF endings, invalid UTF-8, and a final line without a newline all survive unchanged.

- **One archive per Task**. After Finish the Worker sends a single bounded [gzip object](hub-api.md#raw-task-archive). A transient failure retries the whole object. Each attempt releases its buffer. Oversized files are retained and excluded from further compression until restart. A Worker never deletes unconfirmed source evidence.
- **Authorized download**: `GET /v1/tasks/{taskId}/archive` returns the exact uncompressed bytes with the same visibility as a full Task read: Owner/Admin for any Task, the claiming Worker for its own Task. A directly related Task never exposes it. Raw output may contain secrets, so it is never part of a Task summary, Snapshot, related summary, or Worker inventory.
- **Archival storage and optional expiry**: the Hub stores the confirmed compressed archive under `hub/archives/` and keeps it by default indefinitely. When the operator configures `archiveRetentionDays`, the maintenance sweep deletes only the archive file bytes after that age and stamps `pruned_at_ms` while retaining the metadata row for audit; a pruned archive downloads as `404`. The Task and its other associated data are never deleted. The Worker's local directory is pruned only under the Task archive lifecycle after the archive is confirmed ([Storage — Worker Task-directory retention](storage.md#worker-task-directory-retention)).
- **Process Executor**: it has no supported production Harness and produces no archive.

### Process Executor

The plain `process` Executor is kept for tests, demos (including the all-in-one image), and custom bridges. It is not a supported production Harness: it captures no activity and has no session.

### Unchanged Rules

- The Deliverable's Task Result is separate from each Round Result. Clients show the Task Result and per-Round Result separately; there is no Summary fallback.
- Activity never changes Task status and is **not** a verdict.
- Settlement closes the open Round before `finish`; a live Round cannot be finished over. Round Result and Usage are independently reported and Activity cannot gate Finish. Archive delivery is independent and may continue after Finish; the local directory is not pruned until it is confirmed and the Hub's archive stamp is 72 hours old.
- There is no extra LLM call and no hooks, plugins, MCP servers, or file injection: reading the Harness's own stdout is non-invasive.

### Accepted Limitations

- **Cross-Task native Session resume is not supported in `0.1.0`**: `run.sessionId` is captured passively as an observational fact and is never reused by Myrlet to continue or restore a Session across Tasks. Multi-step work continues explicitly through Deliverables, `sourceTaskId`, and scoped Prompts.
- Native Steer and Interrupt support depend on the installed Harness version and its headless interface. A missing native capability is not emulated through TUI, injected extensions, hooks, or extra LLM calls. Claude Code requires `msg_lifecycle_v1` for correlated Steer lifecycle and `interrupt_receipt_v1` plus `interrupt_cancel_queued_v1` for Pause; unsupported versions remain explicitly unsupported.
- The generic ACP executor has no Steer operation, so a running Append is explicitly `unsupported (notSupported)`; ACP Pause uses `session/cancel`. One `kind: acp` Executor is supported per Worker; multiple named ACP agents on one Worker are not supported today and require separate Workers. Model selection uses `session/set_model` and depends on the ACP agent advertising/supporting it; Agent-initiated permission requests are cancelled and filesystem/terminal requests are declined because Myrlet never relays interactive user input.
- Child-agent settlement observes only explicit Harness evidence: Claude Code `local_agent` Agent/Subagent task identity from native task events (ordinary `local_bash` shells, servers, tests, monitors and generic notifications are excluded), and Codex managed child threads with an explicit parent/child relationship in collab tool-call state (ordinary background terminals and experimental background-terminal APIs are excluded). Terminal Codex child state is monotonic against stale running snapshots, while explicit resume or a fresh child turn reopens activity. Pi has no additional child gate. Unmanaged threads, arbitrary OS processes, and a Hub-visible subagent inventory are not added. Runtime-installed version capabilities still bound what is observable; long-lived tracked child work has no idle timer, so use the Task timeout, Close, or Cancel.

## Internal Harness abstraction

Harness-specific behavior lives under `crates/worker/src/harness/`; shared execution machinery stays in `adapter/` (process lifecycle, submission, cancellation) and `activity/` (tailing, sequencing, checkpointing); the Worker app uploads the result. The dependency direction is:

```text
Worker Runtime -> ExecutorAdapter -> HarnessCliAdapter -> Harness (one value per kind)
                                                           |- claude
                                                           |- codex
                                                           |- pi
                                                           `- acp
```

A `Harness` value carries what differs between Harnesses: launch arguments and where a requested model goes, the native append profile, the native handshake, the codec constructor and the Activity-parser constructor. ACP takes its launch arguments from the operator-configured Executor rather than a fixed launch table. `HarnessKind::harness()` is the single kind-to-implementation dispatch. The remaining kind-specific branches are the small closed enums a Harness plugs into — the codec and the Activity `Inner` parser — which stay as explicit enum dispatch. Adding a Harness therefore adds its own module and a variant in each of those enums; shared execution and reporting code does not change. Codec and parser field mapping remain validated against real captures.

## Result, Progress, and Activity Convergence

The claiming Worker is the single writer of lifecycle reports, Round Progress, the Task Result, Deliverable metadata, Activity, and the Task archive. The serialized per-execution driver orders lifecycle transitions and persists them to the durable FIFO before submission; the Hub accepts each `seq` exactly once and rejects stale, gapped, or conflicting reports. Lifecycle and Activity share an origin in the native stream but not a completion path: Activity is observational telemetry, while a proven Round boundary is reported even when its Activity representation cannot be parsed, checkpointed, or uploaded. Finalization never overtakes the active driver's last authoritative observation, and no transition is appended after `Finish`; recovery converges through the same idempotent path when no driver exists. It serializes reconciliation per Task, rereads current local content on every attempt, compares content hashes so an already confirmed value with no outstanding write causes no new upload, and re-upserts an Activity item only when its stored form changes. The Deliverable parts are independent: updating the Task Result, one Artifact, or one Link leaves the other parts untouched, and none of them settles a Round. Round Progress is one latest snapshot per Round; a report for a non-current Round is rejected rather than reattributed. The Hub write boundary validates Task claim ownership, the current Round for Progress, the monotonic `observedAtMs` stamp on Progress and Result, lifecycle sequence and digest, individual `seq` identities for Activity, and Artifact length and SHA-256. There is no Deliverable revision counter, history, multi-writer resolution, content CAS, or separate Result missing/clear business state. Activity keeps no history: a `(taskId, seq)` row is replaced in place while preserving its original optional Round provenance. The Worker persists staged Artifact bytes and pending intent until Hub confirmation. The HTTP request/response shapes live in [Hub API](hub-api.md) and the full Deliverable semantics live in [Deliverables](deliverables.md).
