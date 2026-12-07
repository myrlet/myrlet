# Harness Integration

Myrlet integrates with Harnesses without modifying, forking, hooking, or sandboxing them. The explicit no-sandbox boundary and untrusted-input handling are owned by [Security](authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox).

## Non-Invasive Adapters

Adapters are thin, non-invasive bridges over existing Harness interfaces (preference order: native SDK/API → native event callbacks → CLI / structured output → external process bridge). Initial targets are **Claude Code**, **Codex**, **Pi**, and plain **Process**.

- **Minimal Adapter contract**: retain `submit(request)` and `cancel(execution_ref)`; allow only the native execution controls and Session reference/read operations required by [Interactive execution](#interactive-execution). Keep provider protocol details inside adapters. Do not add speculative discovery, generic reconciliation or reattachment APIs. Unsupported operations remain explicit.
- **Zero intrusion**: Never patch/fork a Harness, inject hooks/extensions/MCP servers, rewrite repo files (`AGENTS.md`, `CLAUDE.md`, `.mcp.json`), or take ownership of Harness Sessions, Workspaces, or Provider Credentials. Native Session read and resume do not change that ownership.
- **End detection & cancellation**: Worker observes the end of local handling and posts HTTP `/finish` without judging success or failure. `cancel(execution_ref)` signals the process group / native interrupt and relays what the backend answered without claiming physical termination of external side effects.

## Interactive execution

The supported production Harnesses use native headless bidirectional interfaces rather than a terminal UI. Pi RPC, Claude Code bidirectional Stream JSON or its supported control interface, and Codex App Server are the integration targets. The plain Process executor remains non-interactive. Preserve the existing unrestricted launch policy and external isolation; do not change permissions merely to manufacture a user-input capability.

- **Pause** interrupts the active Agent Loop, preserving the same Task, claim, Session and working directory while waiting. It is not a process checkpoint. Confirm the interruption and prevent queued input from restarting execution unexpectedly.
- **Resume** continues that Task through the native Session and next prompt/turn, not by replaying the initial Task or creating another claim. Session restoration alone does not start work. Do not automatically retry ambiguous native operations.
- **Append message** uses native active-turn steering or queued follow-up as supported; distinguish a new turn from steering, and never claim immediate delivery if the Harness has only queued the message.
- **User input** answers an actual pending native request by its request identity. It is distinct from Pause and Append. Keep the live Harness waiting; invalidate the request when its execution ends or it is cancelled. An assistant text question followed by normal turn end does not establish a pending native request. Approval is not a substitute for ordinary input, and unsupported input tools remain unavailable.
- **End of handling**: ordinary completion requires adapter-observed settlement: the final turn has ended, no accepted follow-up remains outstanding, and there is no pending native input or pause. An intermediate turn-end is insufficient. An explicit `done` requests final cleanup but is not evidence that the current turn, tool response or process has ended; let accepted work and the current operation settle before normal closure. Serialize native input acceptance and the decision to close handling for each Task: once closing starts, reject further controls except existing cancellation. On cancellation, timeout or unexpected exit, outstanding work may end incomplete; never silently resubmit it. Close the owned execution safely, drain Activity, then report Finish. Cancel follows existing Task cancellation semantics.

Pause and input waiting remain local execution conditions of a dispatched Task, not additional Hub Task states. The [Slot release and recovery rules](worker-protocol.md#restart-recovery) govern bounded waiting and cleanup. The [live control boundary](worker-protocol.md#live-harness-control) governs interaction transport.

## Native Sessions

The Harness owns Session storage, IDs, conversation history, compaction and restore. The Worker may locate and read the native Session data in its configured execution environment and request a native resume; it must not rewrite, migrate, back up, delete, or duplicate the native store. The [Executor configuration](storage.md#workeryaml) may supply a read locator.

For a newly claimed Task, an optional preferred native Session ID is a best-effort input, not a scheduling requirement. Resolve it only within the selected Worker's native Executor environment and the [Session reuse authorization boundary](authorization.md#task-ownership). An ID is not a filesystem path or authorization token. Session reuse does not change the Task's claim or reporting identity.

Apply the following outcomes after the authorization check:

| Native preference outcome | Handling |
| --- | --- |
| Unspecified, no authorized matching Task run on the selected Worker/Executor, or confirmed native Session absence | Start a new Session; do not disclose the existence of unauthorized native Sessions. |
| Authorized Session found, readable and safe to restore | Restore through the native interface, then submit the new Task's startup prompt once. |
| Authorized Session still in use, unreadable, incompatible with the selected environment/CWD, or explicitly rejected for a reason other than absence | Do not reuse or silently start a different Session. Report a local start diagnostic and finish handling using the existing start-failure path only after it is safe to do so. |
| Restore or prompt delivery outcome uncertain | Never retry or start a replacement Session automatically; reconcile or safely end the owned execution under the existing recovery rules. |

The Worker serializes admission of controlled executions to the same native Session, including concurrent claims in separate Slots, and keeps ownership until the original execution is observed ended. An earlier Task's terminal status alone does not establish that its Session is free. This does not claim isolation from independently launched Harnesses outside Myrlet.

Each new Task starts with its own Task directory and current reporting identity. When a previous Task's working location is known, available and authorized, the startup prompt can name it so the Harness decides whether to inspect, copy, reuse or recreate relevant work. Myrlet does not automatically move or copy the directory or runtime files. The current Task's ID, reporting paths and commands supersede any prior Session context. The old Task directory may already have been pruned under [retention](storage.md#worker-task-directory-retention). Terminal Tasks remain terminal.

Keep Session locator, actual working directory and any required environment reference local. The existing run record reports the actual Session ID; the preference is not evidence of the Session actually used. No new Hub Session catalog or native-history synchronization.

## Startup Prompt

The Worker passes its live Hub URL and optional absolute CA bundle path to each launched Harness through `MYRLET_HUB_URL` and `MYRLET_HUB_CA_FILE` for Myrlet CLI calls. It does not change provider trust settings or inject credentials. See [configuration](storage.md#environment-variables).

Every adapter passes the same reporting instructions along with the Task ID, original prompt, absolute Task directory, optional Result path, and concrete `myrlet done <task-id>` command. The Worker expands `<progress-path>` to the absolute `$MYRLET_HOME/worker/tasks/<task-id>/progress.json` and substitutes the registered Task ID in the command.

All adapters share one startup-prompt builder. Its sections are composed in this fixed order:

1. the Myrlet operational and reporting instructions, including the optional structured-context pointer;
2. the concrete context retrieval instructions: `myrlet --json context show <task-id>`, `myrlet --json context prompts read <task-id>`, and the optional `context skills read` form;
3. a `Task prompt:` section containing the original Task prompt **verbatim**.

Prompt and skill bodies are **not inlined**. The first committed claim captures the complete ordered prompt texts and bound skill files in the Worker's local Task record; the Harness actively reads that claim snapshot through the local `context` commands. A replayed claim cannot change the snapshot even if the Hub catalog changes later, and the snapshot survives Worker restart in `task.json`. The startup text is one byte-stable string passed unchanged to every Executor kind.

### Prompt visibility and size

The startup prompt is passed to the Harness but is **not** an Activity item: the submitted Task prompt already lives on the Task, and the exact Harness stdout is preserved independently in the [Task archive](#raw-task-archive). Prompt and skill content is still execution context and must not contain secrets or credentials. The complete claim snapshot is independently bounded to 1 MiB (see [Storage and configuration](storage.md#fixed-constants) and [Prompt and Skill Context](context.md)); the startup prompt passed as one argv value is bounded to 112 KiB with Linux `MAX_ARG_STRLEN` headroom.

The following is the required content of the Progress portion of the prompt:

```text
You may report Progress. Write UTF-8 JSON to <progress-path>. The complete file is
authoritative Progress state. After each complete write, including an estimate-only
update or an empty plan, close the file and optionally notify the Worker:
  myrlet progress sync <task-id>
This notification is best-effort. If the Worker is offline, its control socket is
unavailable, or the command fails, continue your work normally. Do not stop, retry
indefinitely, or treat Progress as failed; reconnect flushing and periodic polling
recover the latest complete snapshot.

Write one object with a required progress array. Each write replaces the whole
report. Include the other steps when one changes. Use {"progress":[]} to report
an explicitly empty plan. Example:
{"progress":[{"index":1,"title":"Build","status":"done","estimateMin":10,"startedAtMs":1000,"endedAtMs":4000},{"index":2,"title":"Test","status":"running","estimateMin":5},{"index":3,"title":"Review","status":"skipped","estimateMin":2}]}

Each step requires index (unique positive integer, stable across reports), title
(nonblank string), status: pending (planned), running (in progress), blocked
(waiting), done (completed), or skipped (will not be performed), and estimateMin.
estimateMin is a positive integer number of minutes (minimum 1) estimating the
step's duration, not a deadline or a timestamp. Every step, including pending and
done, must provide it; revise it when that step's estimate changes. Multiple steps
may be running. Optional detail is a string. startedAtMs and endedAtMs are actual
observations in nonnegative Unix milliseconds: write startedAtMs when the step
actually starts and endedAtMs when it actually finishes. They are never estimated,
never derived from estimateMin or a target clock time, and must be nonnegative; when
both exist the end must be at or after the start. Omit unknown times and never invent
a completion timestamp.
A local sync receipt alone does not confirm Hub storage. Send Progress only through
the local Worker. Create Progress and Result files with private mode 0600. For
atomic replacement, create the temporary file with mode 0600 before writing and
renaming it. Do not change the umask of unrelated workspace operations.
```

The prompt also gives the [fixed raw file and normalized report limits](storage.md#fixed-constants). Extra Task context is available through the CLI. The local `context` commands read only the claim snapshot; they never contact the Hub.

### Structured Task context

A Task may carry structured context beyond its prompt: `input`, `expectedOutput`, and `externalReferences`. The Worker never invents execution semantics for these fields and never reformats them into an interpretation. When any of them is present, the startup prompt names the present field(s) and points the Harness at the canonical source rather than inlining arbitrary JSON that could be truncated or re-escaped:

```text
This Task also carries structured context: input, expectedOutput, externalReferences.
Fetch the complete, authoritative fields with:
  myrlet --json tasks show <task-id>
```

Only the field names that are actually present are listed, in the fixed order `input`, `expectedOutput`, `externalReferences`. The `myrlet --json tasks show <task-id>` command prints the full Task record, so the Harness reads the exact stored values with no size or escaping loss. The prompt's own text (its Progress instructions and the original `prompt`) is otherwise unchanged.

## Progress and Result Files

The Worker creates `worker/tasks/<taskId>/` (`0700`) before launch and owns `task.json`. The Harness inherits the operator's umask; Myrlet does not change it. The Harness writes its own `progress.json` and `result.md` with mode `0600`, including private temporary files before atomic replacement; its stdout is captured into `events.jsonl` and its stderr into `stderr.log`. See [Storage — Data Root](storage.md#data-root-myrlet_home).

- **Progress file ownership**: The Harness may write `progress.json` as a [step snapshot](#progress-steps). The [startup prompt](#startup-prompt) gives the path, format and sync command. The Worker reads and validates the file before reporting it.
- **Result file ownership**: Worker **never** creates, writes, or edits `result.md`. The Harness optionally writes one UTF-8 Markdown Result (max 64 KiB per [Storage and configuration](storage.md#fixed-constants)); Worker polls it, classifies the reading, and reconciles only the Deliverable's Result part by content hash. A missing file is `Absent`; a whitespace-only file is `Empty`; either clears only that Result part. A symlinked, group/world-accessible, oversized, non-UTF-8, or partially written file is `Unreadable` and **never** clears it. Result sync is independent of Progress, Summary, Artifact uploads, Links, and Finish, and never invokes the Harness again. Finish reports observed end of handling without waiting for Result delivery; missing, unreadable, or temporarily unacknowledged Results do not block Finish. A final reconciliation attempt and subsequent fallback polling/restart replay continue independently. The complete Deliverable contract is owned by [Deliverables](deliverables.md).
- **`done` and end of handling**: The Harness may call `myrlet done <task-id>` as its last command; the signal is optional, repeatable, and idempotent. It requests Result reconciliation and signals that handling should end, but is not evidence of process termination. Acknowledge the local command without cutting off its in-flight response. Apply [Interactive execution](#interactive-execution) for settlement and the existing Worker-observed process-group cleanup for safe Finish.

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

The Worker owns full Progress validation before sync:

- Parse bounded JSON with a required `progress` array. Each step requires a unique positive integer `index`, a nonblank string `title`, a `status` of `pending`, `running`, `blocked`, `done`, or `skipped`, and `estimateMin`. Optional `detail` is a string. Apply the [file and normalized report limits](storage.md#fixed-constants).
- `estimateMin` is a positive integer number of minutes, minimum 1. It estimates that step's duration; it is not a deadline, a Unix timestamp, or a whole-Task countdown. Zero, `null`, and omission are invalid. Every step, including `pending` and `done`, must carry one. A later complete report may revise a step's estimate.
- `startedAtMs` and `endedAtMs` are optional actual observations in nonnegative Unix milliseconds. The Harness supplies them when a step actually starts and finishes; the Worker validates and preserves them without synthesizing or rewriting either value. They are never derived from `estimateMin`, a target time, or the Task's finish time. When both exist, the end must be at least the start; a missing end stays absent.
- Reject a partial, missing, malformed, or oversized report without replacing the latest accepted snapshot. A complete report with `"progress": []` is valid, even after a non-empty report. A missing file or `null` array cannot clear progress.

The Harness is the sole writer of `progress.json`. It keeps an index stable across writes and owns each step's status, estimate, and actual timestamps. It preserves the original actual start across updates, records the actual end when the step finishes, and may revise a step's estimate. Several steps may run concurrently. Readers order steps by index. Validation checks each snapshot independently, with no sequential transition rules or inferred step times. The Worker only reads, validates and forwards the complete snapshot.

For change detection the Worker compares all known step fields in index order, including `estimateMin` and the Harness-supplied actual timestamps. Formatting, JSON member order, unknown fields and input array order have no effect. A report changing only a step's estimate is forwarded. The explicit [local sync request](worker-protocol.md#progress-sync) triggers reconciliation; periodic polling provides a fallback. A missed notification can be recovered from the latest valid file.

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
│   └── usage? { inputTokens?, outputTokens?, cacheReadTokens?, cacheWriteTokens?, reasoningTokens? }
├── activityCount
├── activity[] ordered by seq       // Worker-projected ActivityItem records
└── archive                         // exact compressed stdout, downloaded separately
```

The Worker interprets Harness stdout. It assigns `seq` from zero in order of first observation and emits the [typed Activity item](hub-api.md#activity-item) for each logical action. The first genuine input or output event is eligible. Empty stdout produces zero items. The Task definition already carries the submitted prompt. Raw capture proceeds independently of parsing, including malformed or unknown records.

Pair starts, updates and completions using native identifiers scoped to the run and parent. Where a provider only supplies a content index, scope it to its enclosing message or turn. Preserve the item's original `seq` when its payload changes. A completion observed alone may carry its reported outcome. Leave its parent or elapsed time absent if the evidence is ambiguous. End an open item as incomplete when handling ends without a matching completion. Persist the correlation state needed to continue pending items after restart. Re-reading an acknowledged prefix must preserve item identities and usage totals.

Coalesce streamed text, tool arguments and tool progress on the owning item before upload. A matching final snapshot supersedes accumulated partial content. Preserve available bounded partial text or tool output on interruption. A repeated transcript snapshot at turn or agent end must not append the same calls, messages or usage twice. Project a previously unseen event or nested subtype as `unknown`, counted by native type and subtype within an identifiable turn (otherwise within the run), at the first occurrence's `seq`.

### Source mapping

The mappings below describe native observation semantics, including the prior structured CLI event forms. Bidirectional adapters normalize equivalent native events into the same existing Activity kinds; protocol-specific field mappings must be validated against real captures before changing the parser. No new Hub Activity kind or telemetry schema is required by this change.

| Source | Projection rules |
| --- | --- |
| Claude Code | `system/init` supplies session and model. Project assistant text and thinking blocks separately. Match `tool_use`, `tool_result` and `tool_progress` by tool ID and preserve reported parent attribution. Native `Bash`, `Read` and file edits select their specialized kinds. Genuine input text retains its role and any source-reported synthetic flag. Pair `system/task_started` and `system/task_notification` by background task ID. Keep an orphan completion visible. `system/code_change_published` is a standalone notification. `thinking_tokens` provides estimates only where attributable. An error result emits `error`. |
| Codex | `thread.started` identifies the session. `turn.started` and `turn.completed` mark turn boundaries. Correlate item observations by `item.id`. Project `agent_message`, `reasoning`, `command_execution`, `file_change` and `error` from their typed items. A nonzero exit belongs to the command. A failed turn or stream emits an error observation. |
| Pi | Project session, agent and turn boundaries. Merge text, thinking and tool-argument start/delta/end observations with the matching final content block. Correlate `tool_execution_start/update/end` by `toolCallId`, including partial output and reported duration. Reconcile duplicate representations in tool-result messages and turn or agent snapshots. Assistant `stopReason=error` emits an error observation. |

Treat the explicit native operation as evidence: a dedicated read yields `fileRead`, while `cat README.md` in a shell yields `command`. For file changes, derive per-file statistics before discarding edit bodies from the timeline. Count added and removed lines inside successful patch hunks, excluding headers, context and newline markers. A replacement contributes to both counts. Alternatively, diff two complete texts, or count logical lines of a confirmed creation/deletion with its complete content (empty file: zero; a final unterminated line counts). Path-only changes, unknown binary statistics and failed edits have no count. Counts describe a single operation. Never infer changes from shell syntax.

Separate measured duration, reported estimates and observed order. Run-level model, session and usage stay on the run. A reasoning item identifies an emitted block and can carry a provider-designated display summary. Verbatim reasoning, signatures, file contents, patches and raw deltas stay in the Task archive. For stderr see [Progress and Result files](#progress-and-result-files). `sessionId` records the actual native Session used; it is not an authorization principal.

### Run and Summary sources

| Field | Claude Code | Codex | Pi |
| --- | --- | --- | --- |
| Deliverable Summary | `result.result` | last `agent_message` | last assistant message |
| model | `system/init.model` | not emitted → `null` | assistant `message.model` |
| sessionId | `session_id` | `thread.started.thread_id` | `session.id` |
| usage | `result.usage` (totals) | `turn.completed.usage` (totals) | sum of assistant `message.usage` |

### Token Normalization

- **`inputTokens`** always means non-cached input: Codex `input_tokens − cached_input_tokens`; Claude `input_tokens`; Pi `input`.
- **`cacheReadTokens`**: Claude `cache_read_input_tokens`, Codex `cached_input_tokens`, Pi `cacheRead`.
- **`cacheWriteTokens`**: Claude `cache_creation_input_tokens`, Codex `cache_write_input_tokens`, Pi `cacheWrite`.
- **`reasoningTokens`**: Codex only.
- Any value a Harness does not emit stays `null`.
- Across turns and explicit resumes, aggregate only usage attributable to this Task. Normalize deltas versus cumulative reports at the adapter, preserve the Task-level totals on replay, and exclude usage from history predating this Task.

### Upload and Reads

The existing Hub reporting scope, persisted Run Record, Activity kinds, Deliverable, Usage, Progress, Result and raw archive remain unchanged. Do not synchronize native Session files or add durable execution/interaction telemetry, control history, or separate Session/Turn/Execution tables. Live control transport is independent of reporting. Maintain a single Activity sequence across turns and native restores; no duplicate import from historical Session content.

- **Activity upload**: `POST /v1/worker/tasks/{taskId}/activity` with `{ run?, items: [{ seq, kind, … }], summary? }`. `items` are upserted by `(taskId, seq)`, `run` fields are merged as they become known, and a supplied `summary` replaces `deliverable.summary`. The wire shapes live in [Hub API — Worker reporting](hub-api.md#worker-progress-result-finish-activity-deliverable-and-archive-reporting-http).
- **Bounded batches**: The Worker sends an ordered prefix of pending items whose exact encoded request stays below the Hub's fixed 2 MiB request-body bound; successive polls drain the rest in order, so a large backlog never blocks Finish behind a permanently rejected oversized POST. The same bound applies to the request's optional `run` and `summary` fields: a Summary or run identifier too large for the request is replaced by an explicit deterministic note stating its encoded size, and the envelope always leaves room for at least one record. The durable Activity checkpoint advances only once the queue is fully drained; a partially acknowledged backlog is re-parsed from the last accepted offset after a restart and re-upserted by `seq`, which is safe because every item is an idempotent upsert. A single item that cannot fit the bound is uploaded as one deterministic placeholder for its `seq` (same `seq` and `kind`, with `omittedBytes` giving the encoded item size in place of its ordinary `data`), so the omission is explicit and the timeline keeps its identity; a record is never silently truncated or retried forever.
- **Activity storage**: [Storage — Tables](storage.md#tables) owns the stored projection. The Task carries its run fields and Deliverable Summary.
- **No per-item size limit** on the Hub beyond the fixed request-body bound; the Worker applies the batching rule above.
- **Activity reads**: Task detail exposes `deliverable.summary` alongside the `run` record and `activityCount`; `GET /v1/tasks/{id}/activity?after=<seq>&limit=<n>` is paginated by `seq`; the event is `task.activity`; the Snapshot carries only the count. The full Deliverable shape is owned by [Deliverables](deliverables.md).

### Raw Task Archive

The Worker preserves the **exact bytes** the Harness wrote to its stdout, independently of the Activity parser. Do not mix outbound commands or synthetic records into the archive. Keep output order and local process/turn correlation across the logical run; do not finalize on an intermediate turn or while paused/waiting. Unknown event types, nested payloads, malformed lines, empty output, CRLF endings, invalid UTF-8, and a final line without a newline all survive unchanged.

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

- Native interaction availability depends on the installed Harness and its supported launch mode. A missing native capability is not emulated through TUI, injected extensions, hooks, or extra LLM calls.
- A Harness inherits the operator's global agent instructions and may spawn nested Harnesses. Projection uses only observations emitted in the captured stdout of the claimed execution; reading Session history must not import previous Tasks into the current timeline.
- Harnesses persist their own session files in the user's home.
- Harness output still needs human review.

## Result, Progress, and Activity Convergence

The claiming Worker is the single writer of Progress, Deliverable, Activity, and the Task archive. It serializes reconciliation per Task, rereads current local content on every attempt, compares content hashes so an already confirmed value with no outstanding write causes no new upload, and re-upserts an Activity item only when its stored form changes. The Deliverable parts are independent: updating Summary, Result, one Artifact, or one Link leaves the other parts untouched. The Hub write boundary validates Task claim ownership, the monotonic `observedAtMs` stamp on Progress and Result, ordered `seq` values for Activity, and Artifact byte offsets plus final length/SHA-256. There is no Deliverable revision counter, history, multi-writer resolution, content CAS, or separate Result missing/clear business state. Activity keeps no history: a `(taskId, seq)` row is replaced in place. The Hub owns the raw archive's acknowledged compressed prefix and each Artifact's receiving prefix; the Worker persists staged Artifact bytes and pending intent until Hub confirmation. The HTTP request/response shapes live in [Hub API](hub-api.md) and the full Deliverable semantics live in [Deliverables](deliverables.md).
