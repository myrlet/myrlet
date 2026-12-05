# Harness Integration

Myrlet integrates with Harnesses without modifying, forking, hooking, or sandboxing them. The explicit no-sandbox boundary and untrusted-input handling are owned by [Security](authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox).

## Non-Invasive Adapters

Adapters are thin, non-invasive bridges over existing Harness interfaces (preference order: native SDK/API → native event callbacks → CLI / structured output → external process bridge). Initial targets are **Claude Code**, **Codex**, **Pi**, and plain **Process**.

- **Strict 2-method common Adapter contract**: `submit(request)` and `cancel(execution_ref)` **only**.
- **Explicitly forbidden on the generic Adapter trait**: `capabilities()`, `validate()`, `inspect()`, `reconcile()`, `reattach()`, `resume_execution()`, and interactive `input()` / `steer()` / `follow_up()`. Capability differences stay honest and unsupported fields remain absent.
- **Zero intrusion**: Never patch/fork a Harness, inject hooks/extensions/MCP servers, rewrite repo files (`AGENTS.md`, `CLAUDE.md`, `.mcp.json`), or manage Harness Sessions, Workspaces, or Provider Credentials.
- **End detection & cancellation**: Worker detects end of handling locally (e.g., end of the Harness process group or backend turn-end) and posts HTTP `/finish` without judging success or failure. `cancel(execution_ref)` signals the process group / native interrupt and relays what the backend answered without claiming physical termination of external side effects.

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
- **`done` and end of handling**: The Harness may call `myrlet done <task-id>` as its last command; the signal is optional, repeatable, and idempotent. It tells the local Worker that handling finished and requests Result reconciliation, but never terminates the Harness. Worker-observed end of the Harness process group remains the authority for Finish; if `done` is omitted, end of the process group still triggers the final sync and Finish.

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

| Harness | Launch command |
| --- | --- |
| Claude Code | `claude -p --output-format stream-json --verbose --dangerously-skip-permissions` (without `--include-partial-messages`) |
| Codex | `codex exec --json --dangerously-bypass-approvals-and-sandbox` |
| Pi | `pi -p --mode json` |

- **stdin is `/dev/null`**: codex errors and Pi hangs otherwise.
- **Files, not pipes**: stdout goes to `events.jsonl` and stderr to `stderr.log` in the Task directory, so a Worker crash never breaks the Harness.
- **Model selection**: when the Task supplies `execution.preferredModel`, the adapter appends `--model <exact value>` before the startup prompt for Claude Code, Codex, and Pi. Without one the flag is omitted and the Harness default applies. The Worker never validates the value, consults the Executor's operator-declared `models` list, probes availability, or falls back; that reported list is advisory metadata for submitters.
- **Isolation is external**: the Harness can reach everything the Worker user can, so **a Worker MUST run in an isolated VM or container**. Myrlet provides no sandbox itself; that boundary is owned by [Security — Non-Invasive Harness boundary](authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox).

### Activity Model

The claiming Worker maintains one **Deliverable**, reports one **run record**, one ordered **activity timeline**, and one **raw archive** per Task:

```text
Task
├── deliverable                     // one Task-owned container; see Deliverables
├── run?
│   ├── executorKind                // claude | codex | pi
│   ├── model?                      // read from the Harness output only; null when not emitted
│   ├── sessionId?                  // Harness session/thread id, observational only
│   ├── startedAtMs / endedAtMs     // Harness process spawn and exit, Worker clock
│   └── usage? { inputTokens?, outputTokens?, cacheReadTokens?, cacheWriteTokens?, reasoningTokens? }
├── activityCount
├── activity[] ordered by seq       // Worker-projected ActivityItem records
└── archive                         // exact compressed stdout, downloaded separately
```

The Worker interprets Harness stdout. It assigns `seq` from zero in order of first observation and emits the [typed Activity item](hub-api.md#activity-item) for each logical action. The first genuine input or output event is eligible. Empty stdout produces zero items. The Task definition already carries the submitted prompt. Raw capture proceeds independently of parsing, including malformed or unknown records.

Pair starts, updates and completions using native identifiers scoped to the run and parent. Where a provider only supplies a content index, scope it to its enclosing message or turn. Preserve the item's original `seq` when its payload changes. A completion observed alone may carry its reported outcome. Leave its parent or elapsed time absent if the evidence is ambiguous. End an open item as incomplete when handling ends without a matching completion. Persist the correlation state needed to continue pending items after restart. Re-reading an acknowledged prefix must preserve item identities and usage totals.

Coalesce streamed text, tool arguments and tool progress on the owning item before upload. A matching final snapshot supersedes accumulated partial content. Preserve available bounded partial text or tool output on interruption. A repeated transcript snapshot at turn or agent end must not append the same calls, messages or usage twice. Project a previously unseen event or nested subtype as `unknown`, counted by native type and subtype within an identifiable turn (otherwise within the run), at the first occurrence's `seq`.

### Source mapping

| Source | Projection rules |
| --- | --- |
| Claude Code | `system/init` supplies session and model. Project assistant text and thinking blocks separately. Match `tool_use`, `tool_result` and `tool_progress` by tool ID and preserve reported parent attribution. Native `Bash`, `Read` and file edits select their specialized kinds. Genuine input text retains its role and any source-reported synthetic flag. Pair `system/task_started` and `system/task_notification` by background task ID. Keep an orphan completion visible. `system/code_change_published` is a standalone notification. `thinking_tokens` provides estimates only where attributable. An error result emits `error`. |
| Codex | `thread.started` identifies the session. `turn.started` and `turn.completed` mark turn boundaries. Correlate item observations by `item.id`. Project `agent_message`, `reasoning`, `command_execution`, `file_change` and `error` from their typed items. A nonzero exit belongs to the command. A failed turn or stream emits an error observation. |
| Pi | Project session, agent and turn boundaries. Merge text, thinking and tool-argument start/delta/end observations with the matching final content block. Correlate `tool_execution_start/update/end` by `toolCallId`, including partial output and reported duration. Reconcile duplicate representations in tool-result messages and turn or agent snapshots. Assistant `stopReason=error` emits an error observation. |

Treat the explicit native operation as evidence: a dedicated read yields `fileRead`, while `cat README.md` in a shell yields `command`. For file changes, derive per-file statistics before discarding edit bodies from the timeline. Count added and removed lines inside successful patch hunks, excluding headers, context and newline markers. A replacement contributes to both counts. Alternatively, diff two complete texts, or count logical lines of a confirmed creation/deletion with its complete content (empty file: zero; a final unterminated line counts). Path-only changes, unknown binary statistics and failed edits have no count. Counts describe a single operation. Never infer changes from shell syntax.

Separate measured duration, reported estimates and observed order. Run-level model, session and usage stay on the run. A reasoning item identifies an emitted block and can carry a provider-designated display summary. Verbatim reasoning, signatures, file contents, patches and raw deltas stay in the Task archive. For stderr see [Progress and Result files](#progress-and-result-files). `sessionId` remains observational.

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

### Upload and Reads

- **Activity upload**: `POST /v1/worker/tasks/{taskId}/activity` with `{ run?, items: [{ seq, kind, … }], summary? }`. `items` are upserted by `(taskId, seq)`, `run` fields are merged as they become known, and a supplied `summary` replaces `deliverable.summary`. The wire shapes live in [Hub API — Worker reporting](hub-api.md#worker-progress-result-finish-activity-deliverable-and-archive-reporting-http).
- **Bounded batches**: The Worker sends an ordered prefix of pending items whose exact encoded request stays below the Hub's fixed 2 MiB request-body bound; successive polls drain the rest in order, so a large backlog never blocks Finish behind a permanently rejected oversized POST. The same bound applies to the request's optional `run` and `summary` fields: a Summary or run identifier too large for the request is replaced by an explicit deterministic note stating its encoded size, and the envelope always leaves room for at least one record. The durable Activity checkpoint advances only once the queue is fully drained; a partially acknowledged backlog is re-parsed from the last accepted offset after a restart and re-upserted by `seq`, which is safe because every item is an idempotent upsert. A single item that cannot fit the bound is uploaded as one deterministic placeholder for its `seq` (same `seq` and `kind`, with `omittedBytes` giving the encoded item size in place of its ordinary `data`), so the omission is explicit and the timeline keeps its identity; a record is never silently truncated or retried forever.
- **Activity storage**: [Storage — Tables](storage.md#tables) owns the stored projection. The Task carries its run fields and Deliverable Summary.
- **No per-item size limit** on the Hub beyond the fixed request-body bound; the Worker applies the batching rule above.
- **Activity reads**: Task detail exposes `deliverable.summary` alongside the `run` record and `activityCount`; `GET /v1/tasks/{id}/activity?after=<seq>&limit=<n>` is paginated by `seq`; the event is `task.activity`; the Snapshot carries only the count. The full Deliverable shape is owned by [Deliverables](deliverables.md).

### Raw Task Archive

The Worker preserves the **exact bytes** the Harness wrote to its stdout, independently of the Activity parser. Unknown event types, nested payloads, malformed lines, empty output, CRLF endings, invalid UTF-8, and a final line without a newline all survive unchanged.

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

- **Session resume is not supported**: `sessionId` is captured but never reused to continue a Task's Harness session.
- A Harness inherits the operator's global agent instructions and may spawn nested Harnesses. Projection uses only observations emitted in the captured stdout of the claimed execution.
- Harnesses persist their own session files in the user's home.
- Harness output still needs human review.

## Result, Progress, and Activity Convergence

The claiming Worker is the single writer of Progress, Deliverable, Activity, and the Task archive. It serializes reconciliation per Task, rereads current local content on every attempt, compares content hashes so an already confirmed value with no outstanding write causes no new upload, and re-upserts an Activity item only when its stored form changes. The Deliverable parts are independent: updating Summary, Result, one Artifact, or one Link leaves the other parts untouched. The Hub write boundary validates Task claim ownership, the monotonic `observedAtMs` stamp on Progress and Result, ordered `seq` values for Activity, and Artifact byte offsets plus final length/SHA-256. There is no Deliverable revision counter, history, multi-writer resolution, content CAS, or separate Result missing/clear business state. Activity keeps no history: a `(taskId, seq)` row is replaced in place. The Hub owns the raw archive's acknowledged compressed prefix and each Artifact's receiving prefix; the Worker persists staged Artifact bytes and pending intent until Hub confirmation. The HTTP request/response shapes live in [Hub API](hub-api.md) and the full Deliverable semantics live in [Deliverables](deliverables.md).
