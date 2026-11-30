# Harness Integration

Myrlet integrates with Harnesses without modifying, forking, hooking, or sandboxing them. The explicit no-sandbox boundary and untrusted-input handling are owned by [Security](security.md#non-invasive-harness-boundary-explicitly-no-sandbox).

## Non-Invasive Adapters

Adapters are thin, non-invasive bridges over existing Harness interfaces (preference order: native SDK/API → native event callbacks → CLI / structured output → external process bridge). Initial V1 targets are **Claude Code**, **Codex**, **Pi**, and plain **Process**.

- **Strict 2-method common Adapter contract**: `submit(request)` and `cancel(execution_ref)` **only**.
- **Explicitly forbidden on the generic Adapter trait**: `capabilities()`, `validate()`, `inspect()`, `reconcile()`, `reattach()`, `resume_execution()`, and interactive `input()` / `steer()` / `follow_up()`. Capability differences stay honest and unsupported fields remain absent.
- **Zero intrusion**: Never patch/fork a Harness, inject hooks/extensions/MCP servers, rewrite repo files (`AGENTS.md`, `CLAUDE.md`, `.mcp.json`), or manage Harness Sessions, Workspaces, or Provider Credentials.
- **End detection & cancellation**: Worker detects end of handling locally (e.g., end of the Harness process group or backend turn-end) and posts HTTP `/finish` without judging success or failure. `cancel(execution_ref)` signals the process group / native interrupt and relays what the backend answered without claiming physical termination of external side effects.

## Startup Prompt

Worker passes only a **short startup prompt**: minimal Task identification (`taskId` and prompt), the Task directory path, and the concrete `myrlet done <task-id>` command. Harnesses fetch extra Task context via the `myrlet` CLI when needed.

## Progress and Result Files

The Worker creates `worker/tasks/<taskId>/` (`0700`) before launch and owns `task.json`. The Harness writes its own `progress.json` and `result.md`; its stdout is captured into `events.jsonl` and its stderr into `stderr.log`. See [Storage — Data Root](storage.md#data-root-myrlet_home).

- **Progress file ownership**: The Harness may write `progress.json` as a [step snapshot](#progress-steps). The startup prompt gives its path and the array format. The Worker only reads and relays this file.
- **Result file ownership**: Worker **never** creates, writes, or edits `result.md`. The Harness optionally writes one UTF-8 Markdown result (max 64 KiB per [Configuration](configuration.md#fixed-constants)); Worker polls it, classifies the reading, and reconciles the Hub copy by content hash. A missing file is `Absent`; a whitespace-only file is `Empty`; either clears the Hub copy. A symlinked, group/world-accessible, oversized, non-UTF-8, or partially written file is `Unreadable` and **never** clears it. Result sync is independent of Progress and Finish, and never invokes the Harness again.
- **`done` and end of handling**: The Harness may call `myrlet done <task-id>` as its last command; the signal is optional, repeatable, and idempotent. It tells the local Worker that handling finished and requests Result reconciliation, but never terminates the Harness. Worker-observed end of the Harness process group remains the authority for Finish; if `done` is omitted, end of the process group still triggers the final sync and Finish.

### Progress steps

`progress.json` contains the complete current array of steps for this Task. The Harness rewrites the array whenever a step changes, retaining the other steps. For example, one write can end the build and start the tests:

```json
[
  {"index": 1, "title": "Build Worker", "status": "done", "startedAtMs": 1000, "endedAtMs": 4000},
  {"index": 2, "title": "Run tests", "status": "running", "detail": "Checking reconnect", "startedAtMs": 4000, "estimatedEndAtMs": 12000},
  {"index": 3, "title": "Review results", "status": "pending"}
]
```

Each step requires a positive integer `index`, a nonblank `title`, and a `status` of `pending`, `running`, `blocked`, `done`, or `skipped`. The index is unique within a Task and stays with the step across writes. Readers order steps by ascending index. Every `running` step is current, including parallel work. A `blocked` step can explain what it awaits in the optional `detail` string.

The Harness supplies timestamps as Unix milliseconds. It records `startedAtMs` when work begins, can revise `estimatedEndAtMs`, and records `endedAtMs` when it observes the step end. Updates to detail or ETA preserve the original start. Unknown times are omitted. A Worker poll, Hub receipt, cancellation, or Task Finish cannot supply a missing step time.

A valid file contains at least one step. Missing, partial, malformed, duplicate-index, empty, or oversized input leaves the last accepted snapshot intact. Step snapshots use the [fixed Progress bounds](configuration.md#fixed-constants). For change detection, compare the complete known step fields in index order. Formatting, JSON member order, unknown fields, and input array order do not trigger an upload. An ETA-only or status-only change does. If a poll misses a write, the next valid file still supplies every step.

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
- **Isolation is external**: the Harness can reach everything the Worker user can, so **a Worker MUST run in an isolated VM or container**. Myrlet provides no sandbox itself; that boundary is owned by [Security — Non-Invasive Harness boundary](security.md#non-invasive-harness-boundary-explicitly-no-sandbox).

### Activity Model

The claiming Worker reports one **run record** and one ordered **activity timeline** per Task:

```text
Task
├── harnessSummary?                 // last assistant text; absent if none
├── run?
│   ├── executorKind                // claude | codex | pi
│   ├── model?                      // read from the Harness output only; null when not emitted
│   ├── sessionId?                  // Harness session/thread id, observational only
│   ├── startedAtMs / endedAtMs     // Harness process spawn and exit, Worker clock
│   └── usage? { inputTokens?, outputTokens?, cacheReadTokens?, cacheWriteTokens?, reasoningTokens? }
├── activityCount
└── activity[] ordered by seq
    ├── seq 0 { kind: "prompt",   text }   // the exact startup prompt the Worker passed
    ├── { kind: "message",  text }         // intermediate assistant text (the last one is also harnessSummary)
    └── { kind: "toolCall", name, input, output?, isError?, status: running | completed | unknown }
```

- **`seq`** is assigned in order of first appearance. `seq 0` is always the exact startup prompt the Worker passed, so `message` and `toolCall` items interleave in one timeline in emission order.
- **A `toolCall` is upserted by `(taskId, seq)`**: it is written as `running` at start and replaced at end. Any call still unpaired when handling ends becomes `unknown`.
- **No per-event timestamps**: pairing is best-effort, and unparsable lines are skipped.
- **File-modifying tools** (claude `Edit` / `Write` / `MultiEdit`, codex `file_change`, pi `edit` / `write`) keep only the file path(s) and the change kind in `input`, never content or diffs.
- **`sessionId` is observational**: Myrlet never reuses it to resume a Task's Harness session.

### Field Sources

| Field | Claude Code | Codex | Pi |
| --- | --- | --- | --- |
| Tool start / end | `tool_use` / `tool_result` by `tool_use_id` | `item.started` / `item.completed` by `item.id` | `tool_execution_start` / `_end` by `toolCallId` |
| name / input | `name` / `input` | `item.type` / `command` or `changes[].path` | `toolName` / `args` |
| output / isError | `tool_result` text / `is_error` | `aggregated_output` / `exit_code != 0` | `result.content` text / `isError` |
| message | assistant `text` blocks | `agent_message` | assistant `message_end` text |
| harnessSummary | `result.result` | last `agent_message` | last assistant message |
| model | `system/init.model` | not emitted → `null` | assistant `message.model` |
| sessionId | `session_id` | `thread.started.thread_id` | `session.id` |
| usage | `result.usage` (totals) | `turn.completed.usage` (totals) | sum of assistant `message.usage` |

### Token Normalization

- **`inputTokens`** always means non-cached input: Codex `input_tokens − cached_input_tokens`; Claude `input_tokens`; Pi `input`.
- **`cacheReadTokens`**: Claude `cache_read_input_tokens`, Codex `cached_input_tokens`, Pi `cacheRead`.
- **`cacheWriteTokens`**: Claude `cache_creation_input_tokens`, Codex `cache_write_input_tokens`, Pi `cacheWrite`.
- **`reasoningTokens`**: Codex only.
- Any value a Harness does not emit stays `null`.

### Not Collected

- thinking content;
- streaming deltas (`stream_event`, `message_update`, `thinking_tokens`) and partial tool output;
- diffs and file contents of edits;
- Claude-only structured `tool_use_result`;
- cost (unreliable across all three);
- the Harness's self-reported success or failure as a field (it would be a verdict);
- subagent events (top level only);
- system prompts, hook, init, and `permission_denied` events;
- stderr (kept only in the Worker-local `stderr.log`).

### Upload and Reads

- **Upload**: `POST /v1/worker/tasks/{taskId}/activity` with `{ run?, items: [{ seq, kind, … }], harnessSummary? }`. `items` are upserted by `(taskId, seq)`, and `run` fields are merged as they become known. The wire shapes live in [Hub API — Worker reporting](hub-api.md#worker-progress-result-finish-and-activity-reporting-http).
- **Storage**: the Hub table `task_activity(task_id, seq, kind, name, input, output, is_error, status, text)` holds the timeline; the Task carries `harness_summary` and the run fields. See [Storage — Tables](storage.md#tables).
- **No size limits** on activity for now.
- **Reads**: Task detail adds `run`, `activityCount`, and `harnessSummary`; `GET /v1/tasks/{id}/activity?after=<seq>&limit=<n>` is paginated by `seq`; the event is `task.activity`; the Snapshot carries only the count.

### Process Executor

The plain `process` Executor is kept for tests, demos (including the all-in-one image), and custom bridges. It is not a supported production Harness: it captures no activity and has no session.

### Unchanged Rules

- A Summary never replaces a Result (clients show the Result, else the Summary).
- Activity never changes Task status and is **not** a verdict.
- Finish is posted after the final activity flush.
- There is no extra LLM call and no hooks, plugins, MCP servers, or file injection: reading the Harness's own stdout is non-invasive.

### Accepted Limitations

- **Session resume is not supported**: `sessionId` is captured but never reused to continue a Task's Harness session.
- A Harness inherits the operator's global agent instructions and may spawn nested Harnesses, which are not captured.
- Harnesses persist their own session files in the user's home.
- Harness output still needs human review.

## Result, Progress, and Activity Convergence

The claiming Worker is the single writer of Progress, Result, and activity. It serializes reconciliation per Task, rereads current local content on every attempt, compares content hashes so identical Progress/Result values cause no write, and re-uploads an activity item only when its stored form changes. The three streams are independent: updating one leaves the others untouched. The Hub write boundary validates Task ownership, the monotonic `observedAtMs` stamp on Progress and Result, and the ordered `seq` of Activity items, which is the whole conflict story — there is no revision counter, history, multi-writer resolution, content CAS, or distinct missing/clear business state. Activity keeps no history: a `(taskId, seq)` row is replaced in place. The HTTP request/response shapes for these reports live in [Hub API](hub-api.md).
