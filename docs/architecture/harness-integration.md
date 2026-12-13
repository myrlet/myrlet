# Harness Integration

Myrlet integrates with Harnesses without modifying, forking, hooking, or sandboxing them. The explicit no-sandbox boundary and untrusted-input handling are owned by [Security](authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox).

## Non-Invasive Adapters

Adapters are thin, non-invasive bridges over existing Harness interfaces (preference order: native SDK/API → native event callbacks → CLI / structured output → external process bridge). Initial targets are **Claude Code**, **Codex**, **Pi**, and plain **Process**.

- **Minimal Adapter contract**: retain `submit(request)` and `cancel(execution_ref)`, plus one `control(execution_ref, request)` for the live `append` and `close` operations of [Interactive execution](#interactive-execution). Every claimed Harness-backed Task launches a fresh native Session in its private per-Task directory. Keep provider protocol details inside adapters. Do not add cross-Task Session discovery or restore, speculative capability discovery, generic reconciliation, reattachment APIs, or pause/resume state machines. Unsupported operations remain explicit.
- **Zero intrusion**: Never patch/fork a Harness, inject hooks/extensions/MCP servers, rewrite repo files (`AGENTS.md`, `CLAUDE.md`, `.mcp.json`), or restore, resume, migrate, or manage Harness Sessions, Workspaces, or Provider Credentials. The one exception is operator-configured, read-only location of the Session file associated with a claimed Task ([Native Session location](#native-session-location)); Myrlet never reads its records.
- **End detection & cancellation**: Worker observes the end of local handling and posts HTTP `/finish` without judging success or failure. `cancel(execution_ref)` signals the process group / native interrupt and relays what the backend answered without claiming physical termination of external side effects.

## Interactive execution

The supported production Harnesses use native headless bidirectional interfaces rather than a terminal UI: Pi RPC (`pi --mode rpc`), Claude Code bidirectional Stream JSON (`claude -p --input-format stream-json --output-format stream-json`), and Codex App Server (`codex app-server`). The Worker launches each Task with its working directory set to the private per-Task directory and keeps the child's stdin as the native control pipe for the whole logical handling; stdout still goes straight to `events.jsonl`, and the Adapter follows that file for protocol responses and turn events. The plain Process executor remains non-interactive. Preserve the existing unrestricted launch policy and external isolation; do not change permissions or Harness configuration to manufacture a capability.

- **Append message** uses native active-turn steering (`steer`) or a queued next-turn follow-up (`followUp`) within the same active execution, as the Harness supports; distinguish steering from a queued follow-up, and never claim delivery or consumption when the message was only queued. A follow-up the Worker holds in memory until the active turn ends is answered with reason `heldByWorker`; held messages live only in the Worker process for that active execution and are lost (never persisted or resubmitted) if it restarts. A Finish with held messages still undelivered is logged locally.
- **No pending user-input wait**: Native user-input request/response remains unsupported. An assistant text question is not a hold request. No execution parks a Slot waiting for an outstanding native user-input response. Manual completion waits only between turns with no active or pending work and usable control, for a new explicit Append. Major direction changes may still use Cancel and a new Task with explicit context.
- **Settlement**: The Worker observes the native terminal record (Codex `turn/completed`, Claude `result`, Pi `agent_settled`). Retain the existing drain rules for accepted follow-ups and native queues; an intermediate turn end is insufficient. When no turn or pending accepted work remains and the control channel is usable, `auto` starts closing; `manual` becomes idle unless Close has been accepted. Native settlement is not Task success. A rejected native prompt that never started a turn (including the first prompt and a subsequent Append prompt) is not native turn completion: apply the existing pending-work drain rules and, if the driver/control channel is usable, allow manual idle without automatically closing solely because of the rejection. Auto retains existing settlement/closing behavior. A broken or unusable control channel follows existing termination, never idle. Idle describes availability for new input, not completion of any work. An unresolved prompt — no response, no turn-start record and no settlement — is never treated as settlement or replayed; after the [native reconcile bound](storage.md#fixed-constants) elapses it ends the execution through the ordinary close path, so a Task with no whole-execution timeout still converges. A turn that native evidence established is unaffected by that bound and ends on its own settlement or the whole-execution timeout.
- **Idle continuation**: Retain the same driver, stdin pipe, process group, execution reference, native Session, Task directory and Worker Slot. The existing serialized event loop continues listening to native records, commands, timers and process exit. Follow-up Append starts a new turn using the existing native prompt command and Session/Thread, with no repeated bootstrap; idle steering is rejected as `noActiveTurn`. No blocking wait tool, self-hold/self-close command, additional waiting process, poll-driven LLM call or injected hook.
- **Graceful Close**: Serialize Close, Append, settlement and closing in the existing per-execution state machine. Acceptance latches a drain request and rejects subsequent new appends (`closing`) even before stdin closes. Drain the active turn and previously accepted follow-ups under the ordinary rules, then close; idle with no pending work closes immediately. Repeated Close does not reopen the execution or abandon accepted work. Cancel remains available throughout. The existing whole-execution timeout remains a hard bound, including drain; expiry stops accepting work and invokes existing timeout termination regardless of accepted messages. A Close reply acknowledges the request, not Finish. Explicit Close works under either interactive policy through the same implementation; default auto settlement remains unchanged.
- **End of handling**: Reuse the existing closing path: close native stdin, wait the bounded close grace, terminate the group through the existing ProcessRunner if necessary, confirm the original process group is gone, drain Activity and report Finish. Result, Deliverable, final raw archive and retention keep their existing reconciliation. `myrlet done` requests Result reconciliation, never Close or Finish. Cancellation, whole-execution timeout, unexpected exit, broken native control/stdout, shutdown and restart retain existing termination, fencing and uncertainty semantics. Manual policy cannot keep an unusable execution alive. A Hub disconnect alone is not execution end. Never silently resubmit outstanding work.

Implementation verification covers first-prompt rejection, ordinary settlement, subsequent-prompt rejection, and broken control separately in Machine/runtime tests; it asserts idle availability without invented run completion, unchanged default auto settlement, explicit Close under auto and manual, and expiry of the original timeout during idle and graceful drain without premature Finish or Slot release.

The [live control boundary](worker-protocol.md#live-harness-control) governs control transport; the [Slot release and recovery rules](worker-protocol.md#restart-recovery) govern crash cleanup.

### Capability matrix

Verified against Pi `1.6.0`, Claude Code `2.1.337` and Codex CLI `0.172.0`.

| Capability | Pi (RPC) | Claude Code (Stream JSON) | Codex (App Server) |
| --- | --- | --- | --- |
| Append, steer | `steer` (delivered after the current tool calls) | **unsupported** | `turn/steer` on the active turn |
| Append, follow-up | `follow_up` while a turn is active | held by the Worker, sent as the next user message after `result` | held by the Worker, sent as the next `turn/start` after `turn/completed` |
| Append from settled manual idle | `prompt` | next stream-json `user` message | `turn/start` on the existing thread |
| Append after Worker restart | lost | lost | lost |

## Startup Prompt

The Worker passes its live Hub URL and optional absolute CA bundle path to each launched Harness through `MYRLET_HUB_URL` and `MYRLET_HUB_CA_FILE` for Myrlet CLI calls. It does not change provider trust settings or inject credentials. See [configuration](storage.md#environment-variables).

All adapters share one startup-prompt builder and pass its byte-stable output unchanged to every Executor kind. It is the only Myrlet-authored instruction injected at launch: exactly one sentence naming the mandatory Context command with the registered Task ID substituted.

```text
Run myrlet context <task-id>.
```

No Prompt text, Task prompt, reporting rule, source-Task continuation, retry note, or other adapter-authored instruction is inlined. [`myrlet context`](context.md#context) returns the complete reusable guidance from the three claim-snapshotted scoped Prompts plus the submitted Task and its runtime facts in one local call. A replayed claim or Worker restart cannot change them. Append remains explicit user/Owner input and is never synthesized by Myrlet.

The bootstrap is per Task: every claimed Harness-backed Task starts a fresh native Session and receives its startup prompt once. Appended follow-up turns of the same Task do not repeat the bootstrap. One mandatory tool call is the design target, not a guarantee of model compliance; acceptance inspects the actual Harness Activity. A `sourceTaskId` remains Task metadata in the definition; the Worker does not turn it into a second launch prompt.

### Prompt visibility and size

The startup prompt is passed to the Harness but is **not** an Activity item: the submitted Task prompt already lives on the Task, and the exact Harness stdout, including the Context command output, is preserved independently in the [Task archive](#raw-task-archive). Prompt content is execution context and must not contain secrets or credentials. The Context budget and the measured Harness inline limits are owned by [Scoped Prompts and Context](context.md#claim-snapshot).

### Task section runtime facts

The Context's Task section ends with `## Execution facts`: the absolute Task directory, Progress file path, and Result file path for this execution. These facts come from the Worker and never depend on a Prompt. The section contains no behavioral instruction, Progress wording, Deliverable command, or `done` command.

Structured Task fields (`input`, `expectedOutput`, `externalReferences`, `metadata`) appear exactly as stored, as pretty-printed JSON or a list; the Worker never invents execution semantics for them. The submitted Task prompt and acceptance criteria remain verbatim.

## Shipped Hub Prompt

A fresh installation seeds an ordinary, editable Hub Prompt before its first claim. It teaches Progress reporting, synchronization, Result and Deliverable handoff, and completion using the Task runtime facts rather than per-Task paths. The exact initialization, empty-scope, edit, clear, and existing-install rules are owned by [Scoped Prompts and Context](context.md#hub-default-and-empty-scopes). Changing that policy is an ordinary Hub Prompt edit and does not require rebuilding a Worker.

The shipped policy requires a truthful initial Progress report and an update when a step or estimate changes; a short Task may have one step. Missing Progress remains an observation. It never changes Task state, creates a failure verdict, or owns a liveness timer.

## Progress and Result Files

The Worker creates `worker/tasks/<taskId>/` (`0700`) before launch and owns `task.json`. The Harness inherits the operator's umask; Myrlet does not change it. The Harness writes its own `progress.json` and `result.md` with mode `0600`, including private temporary files before atomic replacement; its stdout is captured into `events.jsonl` and its stderr into `stderr.log`. See [Storage — Data Root](storage.md#data-root-myrlet_home).

- **Progress file ownership**: The Harness writes `progress.json` as a [step snapshot](#progress-steps). The Task runtime facts give its path; the effective Hub Prompt supplies the reporting policy, format, and sync command. The Worker reads and validates the file before reporting it.
- **Result file ownership**: Worker **never** creates, writes, or edits `result.md`. The Harness optionally writes one UTF-8 Markdown Result (max 64 KiB per [Storage and configuration](storage.md#fixed-constants)); Worker polls it, classifies the reading, and reconciles only the Deliverable's Result part by content hash. A missing file is `Absent`; a whitespace-only file is `Empty`; either clears only that Result part. A symlinked, group/world-accessible, oversized, non-UTF-8, or partially written file is `Unreadable` and **never** clears it. Result sync is independent of Progress, Summary, Artifact uploads, Links, and Finish, and never invokes the Harness again. Finish reports observed end of handling without waiting for Result delivery; missing, unreadable, or temporarily unacknowledged Results do not block Finish. A final reconciliation attempt and subsequent fallback polling/restart replay continue independently. The complete Deliverable contract is owned by [Deliverables](deliverables.md).
- **`done` and end of handling**: The Harness may call `myrlet done <task-id>` as its last command; the signal is optional, repeatable, and idempotent. It requests Result reconciliation and reports that the Harness has finished its current work; it never requests Close or proves handling ended. Acknowledge the local command without cutting off its in-flight response. Apply [Interactive execution](#interactive-execution) for settlement and the existing Worker-observed process-group cleanup for safe Finish.

### Progress steps

The Harness writes one complete report to `progress.json` whenever a step or that step's estimate changes. It retains the other steps in each write. The `progress` array holds the execution plan; there is no whole-Task estimate or countdown. For example:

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

Across follow-up turns, Progress remains **one cumulative Task-level snapshot**. The Harness reads the existing file, preserves existing steps and stable indices (particularly completed steps and their actual timestamps), revises unfinished steps where appropriate, and appends steps only when additional work warrants them. Each write is still the complete snapshot, bounded across all follow-ups by the existing 64 KiB file and 16 KiB compact complete-report limits in [Storage](storage.md#fixed-constants); rejected oversized writes preserve the latest accepted snapshot. No automatic truncation or compaction engine. No new step is required merely because a message arrived. No per-message or per-turn groups, phases, delta API, history, merge engine or sequential transition checks. This is Harness guidance, not an append-only validation rule. Progress is observational only: all-done, empty, missing or blocked Progress has no effect on Hold, Close, Finish, cancellation, dependency readiness or scheduling.

## Activity Capture

Myrlet shows what a Harness did by reading the Harness's own structured stdout. This is a read of native output, not an injection: there are no hooks, plugins, MCP servers, file injection, or extra LLM call.

### Launch and Isolation

There is exactly one permission mode, and it is unrestricted. Myrlet launches each supported Harness with its approvals and sandbox bypassed, because isolation comes from the VM or container the Worker runs in, not from the adapter.

- **Native launch**: use the headless interfaces defined in [Interactive execution](#interactive-execution). Pass the Task prompt through the native input channel. The adapter owns native initialization, request IDs, protocol framing and capability limitations.
- **Raw capture**: consume native stdout for protocol handling and write its exact bytes to `events.jsonl`; keep stderr in `stderr.log`. The control channel may be lost if the Worker crashes. Process identity alone does not prove reattachment; apply [Restart recovery](worker-protocol.md#restart-recovery).
- **Model selection**: pass `execution.preferredModel` unchanged through the native launch/session interface where supported. Without it, use the Harness default. The Worker never validates it against the operator-maintained `models` list, probes availability, or silently substitutes a model.
- **Isolation is external**: the Harness can reach everything the Worker user can, so **a Worker MUST run in an isolated VM or container**. Myrlet provides no sandbox itself; that boundary is owned by [Security — Non-Invasive Harness boundary](authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox).

### Activity Model

The claiming Worker maintains one **Deliverable**, reports one **run record**, one ordered **activity timeline**, and one **raw archive** per Task:

```text
Task
├── deliverable                     // one Task-owned container; see Deliverables
├── run?
│   ├── executorKind                // claude | codex | pi
│   ├── model?                      // read from the Harness output only; null when not emitted
│   ├── sessionId?                  // actual native session/thread id
│   ├── startedAtMs / endedAtMs     // logical handling start and end, Worker clock
│   ├── endOutcome?                 // completed | failed | interrupted; absent = unknown
│   └── usage? { inputTokens?, outputTokens?, cacheReadTokens?, cacheWriteTokens?, reasoningTokens? }
├── activityCount
├── activity[] ordered by seq       // Worker-projected ActivityItem records
└── archive                         // exact compressed stdout, downloaded separately
```

The Worker interprets Harness stdout. It assigns `seq` from zero in order of first observation and emits the [typed Activity item](hub-api.md#activity-item) for each logical action. The first genuine input or output event is eligible. Empty stdout produces zero items. The Task definition already carries the submitted prompt. Raw capture proceeds independently of parsing, including malformed or unknown records.

Pair starts, updates and completions using native identifiers scoped to the run and parent. Where a provider only supplies a content index, scope it to its enclosing message or turn. Preserve the item's original `seq` when its payload changes. A completion observed alone may carry its reported outcome. Leave its parent or elapsed time absent if the evidence is ambiguous. End an open item as incomplete when handling ends without a matching completion. Persist the correlation state needed to continue pending items after restart. Re-reading an acknowledged prefix must preserve item identities and usage totals.

Coalesce streamed text, tool arguments and tool progress on the owning item before upload. A matching final snapshot supersedes accumulated partial content. Preserve available bounded partial text or tool output on interruption. A repeated transcript snapshot at turn or agent end must not append the same calls, messages or usage twice. Project a previously unseen event or nested subtype as `unknown`, counted by native type and subtype within an identifiable turn (otherwise within the run), at the first occurrence's `seq`.

### Source mapping

The mappings below describe the native bidirectional observation semantics. The adapter normalizes each Harness's native events into the same existing Activity kinds; protocol-specific field mappings are validated against real captures before changing a parser. Pre-release, the superseded one-shot CLI event forms are removed rather than kept as a second path. No new Hub Activity kind or telemetry schema is required by this change.

| Source | Projection rules |
| --- | --- |
| Claude Code | The first `system/init` supplies the session and model and opens the session once; a bidirectional process re-emits `init` per turn without reopening it. Project assistant text and thinking blocks separately. A nonempty `thinking` string is non-redacted emitted reasoning and becomes the reasoning `text`, bounded by [the fixed reasoning-text bound](storage.md#fixed-constants); a provider-designated `summary` remains the distinct `displaySummary`. Never project a `signature`, a `redacted_thinking` block, encrypted data, or another hidden payload. Match `tool_use`, `tool_result` and `tool_progress` by tool ID and preserve reported parent attribution. Native `Bash`, `Read` and file edits select their specialized kinds. Replayed `user` records echo what the Worker sent: the first is the startup prompt (not an Activity item) and each later one is a genuine `user` message; a tool-result `user` record remains a tool result. Pair `system/task_started` and `system/task_notification` by background task ID. Keep an orphan completion visible. `system/code_change_published` is a standalone notification. `thinking_tokens` provides estimates only where attributable. Each `result` closes one turn and contributes its Summary; an error result emits `error`. `control_request`, `control_response` and `system/session_state_changed` are protocol and connection state only. |
| Codex | `thread/started` (or the `thread/start` reply) identifies the session and model. `turn/started` and `turn/completed` mark turn boundaries; a `failed` or `interrupted` turn emits an error. Correlate item observations by `item.id`. Project `userMessage`, `agentMessage`, `reasoning` (provider summary only), `commandExecution`, `fileChange`, `mcpToolCall`, `webSearch` and `error` from their typed items; the first `userMessage` is the startup prompt and is not an Activity item, while later ones are `user` messages. A nonzero command exit belongs to the command. JSON-RPC responses, server-to-client requests and non-Activity notifications (`thread/status/changed`, `account/rateLimits/updated`, MCP startup status, warnings, item deltas already folded into the final item) are protocol only. |
| Pi | Project session, agent and turn boundaries; the `session` record or a `get_state` reply supplies the session id and model. Merge text, thinking and tool-argument start/delta/end observations (`message_update.assistantMessageEvent` included) with the matching final content block. Correlate `tool_execution_start/update/end` by `toolCallId`, including partial output and reported duration. Reconcile duplicate representations in tool-result messages and turn or agent snapshots. The first user message is the startup prompt and is not an Activity item; each later user message is projected once. `response`, `queue_update` and `extension_ui_request` are protocol only. Assistant `stopReason=error` emits an error observation. |

Treat the explicit native operation as evidence: a dedicated read yields `fileRead`, while `cat README.md` in a shell yields `command`. For file changes, derive per-file statistics before discarding edit bodies from the timeline. Count added and removed lines inside successful patch hunks, excluding headers, context and newline markers. A replacement contributes to both counts. Alternatively, diff two complete texts, or count logical lines of a confirmed creation/deletion with its complete content (empty file: zero; a final unterminated line counts). Path-only changes, unknown binary statistics and failed edits have no count. Counts describe a single operation. Never infer changes from shell syntax.

Separate measured duration, reported estimates and observed order. Run-level model, session and usage stay on the run. A reasoning item identifies an emitted block and can independently carry non-redacted text the provider emitted and a provider-designated display summary; the [source mapping](#source-mapping) owns which Harnesses supply each form. Other verbatim reasoning bodies, signatures, file contents, patches and raw deltas stay only in the Task archive. For stderr see [Progress and Result files](#progress-and-result-files). `sessionId` records the actual native Session used; it is not an authorization principal.

### Run and Summary sources

| Field | Claude Code | Codex | Pi |
| --- | --- | --- | --- |
| Deliverable Summary | last `result.result` | last completed `agentMessage` | last assistant message |
| model | `system/init.model` | `thread` result / `thread/started` `model` (absent → `null`) | `get_state` model or assistant `message.model` |
| sessionId | `system/init.session_id` | `thread/start` `thread.id` / `thread/started` `thread.id` | `session.id` or `get_state.sessionId` |
| endOutcome | the final `result`'s `terminal_reason` and `is_error` (`completed`, `api_error` → `failed`, `aborted*` → `interrupted`) | the final `turn/completed` `turn.status` (`completed`, `failed`, `interrupted`) | `agent_settled` together with the final assistant `stopReason` of the same turn (`aborted: true` or `stopReason: "aborted"` → `interrupted`; `"error"` → `failed`; `"stop"` → `completed`; any other or absent `stopReason` → absent) |
| usage | sum of every `result.usage` (per-turn deltas) | sum of `thread/tokenUsage/updated.tokenUsage.last` (never `total`) | sum of assistant `message.usage` |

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

Only the **last turn that actually ran** decides the outcome. A rejected prompt that never started a turn supplies no terminal-turn evidence and must not manufacture `completed`; with no conclusive executed turn the outcome is absent. A new turn (an appended
follow-up, another Claude `system/init`, a Codex `turn/started`, or a Pi `agent_start`)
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
- Across turns of the same Task, sum per-turn usage deltas: Claude `result.usage` and Codex `tokenUsage.last` are per-turn deltas (never sum Codex's cumulative `tokenUsage.total`), while Pi reports per-assistant-message usage. A restart replays the accepted prefix from a fresh parser so the Task-level totals are recomputed once rather than added to the persisted values.

### Upload and Reads

The existing Hub reporting scope, persisted Run Record, Activity kinds, Deliverable, Usage, Progress, Result and raw archive remain unchanged. Do not synchronize native Session files or add durable execution/interaction telemetry, control history, or separate Session/Turn/Execution tables. Live control transport is independent of reporting. The [live execution observation](worker-protocol.md#live-execution-observation) is ephemeral and separate from the final run record. Maintain a single Activity sequence across turns of the Task.

- **Activity upload**: `POST /v1/worker/tasks/{taskId}/activity` with `{ run?, items: [{ seq, kind, … }], summary? }`. `items` are upserted by `(taskId, seq)`, `run` fields are merged as they become known, and a supplied `summary` replaces `deliverable.summary`. The wire shapes live in [Hub API — Worker reporting](hub-api.md#worker-progress-result-finish-activity-deliverable-and-archive-reporting-http).
- **Bounded batches**: The Worker sends an ordered prefix of pending items whose exact encoded request stays below the Hub's fixed 2 MiB request-body bound; successive polls drain the rest in order, so a large backlog never blocks Finish behind a permanently rejected oversized POST. The same bound applies to the request's optional `run` and `summary` fields: a Summary or run identifier too large for the request is replaced by an explicit deterministic note stating its encoded size, and the envelope always leaves room for at least one record. The durable Activity checkpoint advances only once the queue is fully drained; a partially acknowledged backlog is re-parsed from the last accepted offset after a restart and re-upserted by `seq`, which is safe because every item is an idempotent upsert. A single item that cannot fit the bound is uploaded as one deterministic placeholder for its `seq` (same `seq` and `kind`, with `omittedBytes` giving the encoded item size in place of its ordinary `data`), so the omission is explicit and the timeline keeps its identity; a record is never silently truncated or retried forever.
- **Activity storage**: [Storage — Tables](storage.md#tables) owns the stored projection. The Task carries its run fields and Deliverable Summary.
- **No per-item size limit** on the Hub beyond the fixed request-body bound; the Worker applies the batching rule above.
- **Activity reads**: Task detail exposes `deliverable.summary` alongside the `run` record and `activityCount`; `GET /v1/tasks/{id}/activity?after=<seq>&limit=<n>` is paginated by `seq`; the event is `task.activity`; the Snapshot carries only the count. The full Deliverable shape is owned by [Deliverables](deliverables.md).

### Raw Task Archive

The Worker preserves the **exact bytes** the Harness wrote to its stdout, independently of the Activity parser. Do not mix outbound commands or synthetic records into the archive. Keep output order and local process/turn correlation across the logical run; do not finalize on an intermediate turn before handling settles. Unknown event types, nested payloads, malformed lines, empty output, CRLF endings, invalid UTF-8, and a final line without a newline all survive unchanged.

- **One archive per Task**: the Worker gzip-compresses `events.jsonl` losslessly and uploads the compressed stream in bounded chunks (`POST /v1/worker/tasks/{taskId}/archive/chunks`). Chunk offsets are byte offsets in the compressed stream. The Hub owns the durable acknowledged prefix; the Worker persists only whether the Hub confirmed the archive. The compressed stream is cached in memory for the delivery and released on confirmation, never persisted, so retries do not recompress it. Each reconciliation uploads a bounded number of chunks and the regular report poll continues the transfer, so one large archive cannot monopolize the report loop. The bounded upload still shares that loop, so other Task reports may be delayed by the bounded work, but they are not starved by an unbounded transfer. A repeated chunk must match the stored prefix and a chunk that overlaps it may extend it. A restarted Worker recompresses deterministically and resends from offset zero; the receipt reports the accepted prefix, so delivery resumes there. An offset-zero chunk that conflicts with an unconfirmed prefix replaces it, so a changed or corrupted partial transfer converges instead of retrying forever. Once confirmed, the archive is immutable, and the Worker keeps its local `events.jsonl` until then.
- **Fixed size bounds**: one chunk is bounded by [the fixed chunk size](storage.md#fixed-constants); the total compressed archive is bounded to 32 MiB and the uncompressed archive to 128 MiB. The Hub enforces the uncompressed bound independently of the Worker-declared `rawLength`. An oversized archive fails explicitly with `413 ArchiveTooLarge` without truncating the raw stream, confirming delivery, or deleting the Worker copy.
- **Verification before confirmation**: `POST /v1/worker/tasks/{taskId}/archive/finalize` declares the uncompressed `rawLength` and `rawSha256`. The Hub decompresses its stored stream within the fixed bounds, verifies both values, and only then confirms the archive. A mismatch discards the receiving bytes and returns `409 ArchiveVerificationFailed`; an unconfirmed archive is not downloadable. A declaration against an already confirmed archive must match its stored facts; a different declaration returns `409 ArchiveConflict`, and the Worker retains its differing local stdout unconfirmed.
- **Authorized download**: `GET /v1/tasks/{taskId}/archive` returns the exact uncompressed bytes with the same visibility as a full Task read: Owner/Admin for any Task, the claiming Worker for its own Task. A directly related Task never exposes it. Raw output may contain secrets, so it is never part of a Task summary, Snapshot, related summary, or Worker inventory.
- **No Hub-side archive expiry**: the Hub never deletes a confirmed or partial archive through Task lifecycle maintenance. It retains Task-associated data, and the Worker's local directory is pruned only under the Task archive lifecycle after the archive is confirmed ([Storage — Worker Task-directory retention](storage.md#worker-task-directory-retention)).
- **Process Executor**: it has no supported production Harness and produces no archive.

### Process Executor

The plain `process` Executor is kept for tests, demos (including the all-in-one image), and custom bridges. It is not a supported production Harness: it captures no activity and has no session.

### Unchanged Rules

- The Deliverable keeps Summary and Result as separate parts. Clients show the Result when present, otherwise the Summary.
- Activity never changes Task status and is **not** a verdict.
- Finish is posted after the final activity flush. Archive delivery is independent and may continue after Finish; the local directory is not pruned until it is confirmed and the Hub's archive stamp is 72 hours old.
- There is no extra LLM call and no hooks, plugins, MCP servers, or file injection: reading the Harness's own stdout is non-invasive.

### Accepted Limitations

- **Cross-Task native Session resume is not supported in `0.1.0`**: `run.sessionId` is captured passively as an observational fact and is never reused by Myrlet to continue or restore a Session across Tasks. Multi-step work continues explicitly through Deliverables, `sourceTaskId`, and scoped Prompts.
- Native `append` delivery (`steer` versus queued follow-up) depends on the installed Harness and its headless interface. A missing native capability is not emulated through TUI, injected extensions, hooks, or extra LLM calls.

## Native Session location

**Persistence belongs to the operator; location belongs to Myrlet.** The operator installs, configures, authenticates, upgrades, and stores the Harness however they choose. When the operator names a Session root in `worker.yaml`, the Worker can resolve the one native Session file the Harness wrote for a claimed Task and confirm it is readable. This release of the capability stops there: Myrlet never reads Session records, never reports their content, and never adds them to Activity. **No Task runtime path calls the resolver yet**, so a Task records no Session location or diagnostic; the capability is exercised by tests and real-Harness acceptance only.

- **Optional configuration**: an Executor may declare an absolute local `sessionDir` ([`worker.yaml`](storage.md#workeryaml)). It is accepted and validated, stays local to the Worker, and is never reported in the inventory, a Task, or an API. It is rejected for the plain `process` Executor and for an empty, relative, or `..`-containing path. A missing or unreadable directory is not a configuration error and never affects execution. Omitting it disables resolution. A `sessionDir` change is a local-only reload, like Executor `path`/`args`.
- **Attribution by the native ID and a strict layout, never by time**: the Worker already observes `run.sessionId` from the Harness's own stdout. Resolution matches only a file name in the Harness's verified format that carries that full ID. For Pi and Claude Code the Harness writes under the directory it derives from the Task's own working directory, so that directory is an authoritative boundary; there is no whole-root fallback, and a matching name in another project directory is not this Task's Session. Codex has no cwd component; its authoritative scope is the root's numeric `YYYY/MM/DD` partitions. It never guesses from modification time, never selects an unrelated or manually created Session, and never crosses Tasks. Concurrent Tasks sharing one root resolve their own files.
- **Bounded, fd-relative, and read-only**: the search is capped by a fixed directory-entry budget. On Unix the root is opened once and descended through `openat` with `O_NOFOLLOW` on directories and on the final regular file, so a path is never reopened by name and cannot escape the root through a rename or symlink race. The file is opened only to confirm read access; its contents are never read. Resolution never writes, renames, or deletes a native file. A returned path is a point-in-time observation for display, not a permanently safe handle.
- **Explicit outcomes**: no observed ID, an unsafe ID, an unavailable root, no completed match, more than one match, an unreadable file, and an incomplete search (entry budget or an unreadable directory) are distinct outcomes. A search that did not finish never reports success on an unproven unique candidate and never reports a plain "not found"; proven ambiguity always wins. Each is a path-free diagnostic; none is a Task verdict and none delays Finish, cancellation, shutdown, or Slot release.
- **Verified layouts**: the layout below was verified against real files. A future Harness version that changes it yields "not found" rather than a wrong read.

| Harness | Session root (`sessionDir`) | File layout | Native ID mapping |
| --- | --- | --- | --- |
| Pi `1.6.0` | `<agent>/sessions` | `--<cwd with / → ->--/<timestamp>_<sessionId>.jsonl` | `get_state.sessionId` |
| Claude Code `2.1.340` | `<config>/projects` | `<cwd with /, ., _ and space → ->/<sessionId>.jsonl` | `system/init.session_id` |
| Codex `0.174.0` | `<codex home>/sessions` | `YYYY/MM/DD/rollout-<timestamp>-<threadId>.jsonl` | `thread/start` `thread.id` |

- **Scope limits**: only the three supported Harness kinds, only the current Task's own Session, and location plus read-access verification only. No record content, transcript collection, Activity item, runtime consumer, resume, import, backup, migration, cross-Task discovery, or write to the operator's Session store. The operator remains responsible for persistence, retention, and backups.

## Internal Harness abstraction

Harness-specific behavior lives under `crates/worker/src/harness/`; shared execution machinery stays in `adapter/` (process lifecycle, submission, cancellation) and `activity/` (sequencing, checkpointing, reporting). The dependency direction is:

```text
Worker Runtime -> ExecutorAdapter -> HarnessCliAdapter -> Harness (one value per kind)
                                                           |- claude
                                                           |- codex
                                                           `- pi
```

A `Harness` value carries what differs between Harnesses: launch arguments and where a requested model goes, the native append profile, the native handshake, the codec constructor, the Activity-parser constructor, and the Session-file layout. `HarnessKind::harness()` is the single kind-to-implementation dispatch. The remaining kind-specific branches are the small closed enums a Harness plugs into — the codec, the Activity `Inner` parser, and the Session `Layout` — which stay as explicit enum dispatch. Adding a Harness therefore adds its own module and a variant in each of those enums; shared execution and reporting code does not change. Codec and parser field mapping remain validated against real captures.

## Result, Progress, and Activity Convergence

The claiming Worker is the single writer of Progress, Deliverable, Activity, and the Task archive. It serializes reconciliation per Task, rereads current local content on every attempt, compares content hashes so an already confirmed value with no outstanding write causes no new upload, and re-upserts an Activity item only when its stored form changes. The Deliverable parts are independent: updating Summary, Result, one Artifact, or one Link leaves the other parts untouched. The Hub write boundary validates Task claim ownership, the monotonic `observedAtMs` stamp on Progress and Result, ordered `seq` values for Activity, and Artifact byte offsets plus final length/SHA-256. There is no Deliverable revision counter, history, multi-writer resolution, content CAS, or separate Result missing/clear business state. Activity keeps no history: a `(taskId, seq)` row is replaced in place. The Hub owns the raw archive's acknowledged compressed prefix and each Artifact's receiving prefix; the Worker persists staged Artifact bytes and pending intent until Hub confirmation. The HTTP request/response shapes live in [Hub API](hub-api.md) and the full Deliverable semantics live in [Deliverables](deliverables.md).
