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

- **Progress file ownership**: Worker **never** creates, writes, or edits `progress.json`. The Harness optionally writes bounded JSON (`{ "text": "..." }`, unknown fields ignored, max 64 KiB file / 16 KiB text per [Configuration](configuration.md#fixed-constants)); Worker watches changes and relays them via Hub HTTP. Never make an extra LLM call to generate Progress.
- **Result file ownership**: Worker **never** creates, writes, or edits `result.md`. The Harness optionally writes one UTF-8 Markdown result (max 64 KiB per [Configuration](configuration.md#fixed-constants)); Worker polls it, classifies the reading, and reconciles the Hub copy by content hash. A missing file is `Absent`; a whitespace-only file is `Empty`; either clears the Hub copy. A symlinked, group/world-accessible, oversized, non-UTF-8, or partially written file is `Unreadable` and **never** clears it. Result sync is independent of Progress and Finish, and never invokes the Harness again.
- **`done` and end of handling**: The Harness may call `myrlet done <task-id>` as its last command; the signal is optional, repeatable, and idempotent. It tells the local Worker that handling finished and requests Result reconciliation, but never terminates the Harness. Worker-observed end of the Harness process group remains the authority for Finish; if `done` is omitted, end of the process group still triggers the final sync and Finish.

## Activity Capture

Myrlet reads a Harness's own structured stdout to show what it did. This is a read of the Harness's native output, not an injection.

- **Launch flags**: claude `-p --output-format stream-json --verbose`; codex `exec --json`; pi `-p --mode json`. stdin is `/dev/null` (in local captures codex errors and pi hangs otherwise). The Process executor is unchanged.
- **Files, not pipes**: stdout is written to `events.jsonl` and stderr to `stderr.log` in the Task directory, so a Worker crash never breaks the Harness.
- **Parsing**: The Worker tails `events.jsonl` (offset persisted in `task.json`, resumed after restart) and maps each Harness's events into `ToolCall { name, input, output, isError }` and `Summary { text }`. Capture is best-effort for display: no timestamps are recorded, start/end pairing is not strict, and unparsable lines are skipped. Sources: claude pairs `tool_use` and `tool_result` blocks and takes the final `result` event as the Summary; codex uses `item.started` / `item.completed` and the last `agent_message`; pi uses `tool_execution_start` / `tool_execution_end` and the last assistant message.
- **Upload**: append-only with a Worker-assigned `seq` via `POST /v1/worker/tasks/{taskId}/activity` (`{ toolCalls: [...], harnessSummary? }`), idempotent by `(taskId, seq)`. The Worker uploads the Harness Summary as `harnessSummary` with the final flush and posts Finish after it.
- **Rules**: a Summary never replaces a Result (clients show the Result, else the Summary). Activity never changes Task status and is not a verdict.

## Result, Progress, and Activity Convergence

The claiming Worker is the single writer of Progress, Result, and activity. It serializes reconciliation per Task, rereads current local content on every attempt, and compares content hashes so equal values cause no write. The three streams are independent: updating one leaves the others untouched. The Hub write boundary validates Task ownership and the monotonic `observedAtMs` / `seq` stamps, which is the whole conflict story — there is no revision counter, history, multi-writer resolution, content CAS, or distinct missing/clear business state. The HTTP request/response shapes for these reports live in [Hub API](hub-api.md).
