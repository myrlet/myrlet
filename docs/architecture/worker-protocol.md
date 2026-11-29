# Worker Protocol and Execution

Workers initiate authenticated **WSS** connections to Hub so Workers behind NAT/firewalls require no inbound ports.

**Channel split:**
- **WSS** carries handshake, heartbeats, **wakeup hints**, and `task.cancel` commands/responses.
- **Hub HTTP** carries **claims** (`POST /v1/workers/claim`), Harness-authored **Progress** (`POST /v1/worker/tasks/{taskId}/progress`), the latest Markdown **Result** (`POST/GET /v1/worker/tasks/{taskId}/result`), Worker-reported **Finish** (`POST /v1/worker/tasks/{taskId}/finish`), and **activity** (`POST /v1/worker/tasks/{taskId}/activity`).
- **CLI (`myrlet`)** is the **only** supported channel for a Harness to inspect or operate on Myrlet Tasks. Harnesses never connect to Worker WSS or Hub internals directly. Execution-local commands (`done`, `result check/sync/status`) reach the Worker's local control socket; they never talk to the Hub directly.

## Worker Topology, Enrollment, and Inventory

- **One Worker per `MYRLET_HOME`**: Each Worker deployment has one stable `workerId` (`wkr_` + 12 Crockford Base32 chars, cryptographically random, never derived from hardware/MAC). Slots are internal concurrency targets inside one Worker—do not create multiple Workers merely for multiple Harnesses or concurrent Tasks. The Worker holds an exclusive `MYRLET_HOME/worker/worker.lock` for its process lifetime, so a second Worker cannot run on the same home.
- **Shared Agent authority**: Every Agent/Harness started within a Worker uses that Worker's Myrlet identity and credential, with its Hub-assigned `worker` or `owner` tier. Agent IDs and Harness/session identifiers are observational metadata only; they cannot authenticate or narrow the Worker's authority. Owner may read Agent runtime state only to the extent the Worker reports it. V1 does not define a separate Agent-state WSS frame or introspect Harness-private subagents/Sessions; richer Agent telemetry requires a separate approved protocol contract.
- **Basic Host facts only**: Worker Core detects only OS, CPU architecture, and deployment mode (`native` / `container`). It **never** probes, installs, upgrades, or manages toolchains, SDKs, or Harness binaries/profiles.
- **Single-step pairing**:
  1. Admin issues a short-lived one-time code via `POST /v1/enrollment-codes`.
  2. Worker redeems it via `POST /v1/pair` and receives `{ hubId, workerId, credential }` in one step.
  3. Hub stores only the credential's SHA-256 verifier; Worker writes `worker/credentials.json` atomically (`0600`).
  4. Worker connects over WSS and presents its Slot/Capability/Executor inventory in `worker.hello`.
- Capability states use the closed enum `available | degraded | unavailable`.
- Credential rotation (`rotate`) and revocation (`revoke`) close the Worker's active WSS session.

## Worker Trust and Configuration Review

The Hub stores two **Security & Trust** policies, both default on. A settings write takes effect for subsequent decisions and leaves existing decisions in place. Pairing, approval, and configuration apply are serialized by the single SQLite writer.

| Policy | Decision point | On | Off |
| --- | --- | --- | --- |
| `requireWorkerApproval` | Successful Pair | Pending until Admin approves | Approved immediately |
| `requireConfigurationApply` | A reported configuration that differs from the applied one | New work waits until an Admin applies it | The changed report is applied in the same transaction |

Admin-only `GET`/`PATCH /v1/settings/security-trust` reads or updates one or both booleans.

- A pending Worker can connect, send heartbeats, present its configuration, and perform ordinary reads, but it **claims nothing**. Admin may approve or revoke it.
- **Two snapshots per Worker**: the Hub keeps the **Reported Config** (latest received from `worker.hello`) and the **Applied Config** (what it schedules against). Each carries `configSha256`, the SHA-256 of its canonical reviewable content.
- **Reviewable content**: Slots, enabled flags, roles, capabilities and their states, advisory capacity, and ordered Executor IDs and kinds. Executor order matters for default selection. Host observations and timestamps remain ordinary telemetry. Commands, arguments, timeouts, credentials, and the Hub URL stay local.
- **Apply by content hash**: Admin-only `POST /v1/workers/{id}/config/apply` takes `{ configSha256 }` and applies the Reported Config only if its hash equals the supplied value, so a newer, unreviewed report can never be applied by mistake. A mismatch returns `409 InvalidTransition`; the response is `{ appliedConfigSha256 }`.
- **Pending is derived**: a configuration is pending when the reported hash differs from the applied hash. Nothing extra is stored.
- **Scheduling**: the Hub offers new work, and accepts a claim, only when the Worker is approved and its `reportedConfigSha256` equals its `appliedConfigSha256`.
- **Re-pairing** a revoked Worker ID clears both snapshots. An Apply binds to content, so no counter, revision, or other ordering metadata exists.
- **Scheduling-change reload**: the Worker watches its local `worker.yaml` and validates a replacement before activating it. An invalid edit keeps the last valid runtime configuration and reports a local diagnostic. For a valid scheduling change the Worker reconnects its WSS session; the new `worker.hello` carries the new inventory, and the Hub records it as the Reported Config before sending `hub.welcome`. Until it is applied, the Hub stops offering that Worker new work; in-flight work is unaffected. A telemetry-only edit changes no scheduling fact and requires no reconnect. A reload never writes `worker.yaml`, installs a Harness, or restarts one, and never strands a running execution.
- Configuration changes arrive only by reconnect. There is no separate inventory frame or exchange, no pause-until-ack, and no revision number.

## Wakeup and Claim

1. For a `queued` Task whose dependencies are all `finished`, the Hub selects one online, approved, unrevoked and configuration-applied Worker with an enabled Slot that meets the Task's required capabilities. It sends `hub.wakeup { taskId, eligibleSlotIds }`. The first hint may honor `preferredWorkerId`. The bounded periodic scan rotates subsequent hints in Worker ID order while the Task remains queued. Rotation is held in memory.
2. The hint leaves the Task queued and creates neither a reservation nor a claim. The Worker selects one of the hinted Slots that is free locally and explicitly claims with the Task ID and Slot ID (`POST /v1/workers/claim`).
3. Before committing the claim the Hub atomically rechecks approval, configuration apply (`reportedConfigSha256 == appliedConfigSha256`), a live Worker connection, readiness, Slot eligibility, and claim uniqueness. Clearing the approval or apply gate triggers a wakeup pass for queued Tasks. The Worker keeps an unanswered claim in memory and retries the same Task and Slot after reconnect. The Hub returns the same claimed Task to its original Worker and Slot.
4. The winning Worker durably registers `taskId` in its per-Task directory before invoking the Harness. A replay for a registered Task does not invoke the Harness again. If the Worker process itself is lost before registration, the Hub retains the claim and exposes the outstanding Task.

Slot and Capability are hard constraints. `preferredWorkerId`, `preferredRole`, and `preferredExecutorId` are soft preferences that never block a claim.

## Current Connection

- The Hub keeps each Worker's **current WSS connection in memory**. Frames from a superseded connection are dropped and that connection is closed.
- A claim requires that the Worker currently holds a live connection; an offline Worker cannot claim over HTTP.
- Any valid frame from Hub refreshes the Worker's lease deadline. Missing heartbeats mark the Worker offline and trigger reconnect, but **never prove execution stopped**. Heartbeat interval is the fixed 5 s constant and lease TTL is the fixed 15 s constant; neither is configurable.
- If one credential is copied to two hosts, the newest connection wins and the Hub logs the repeated replacement.

## Minimal WSS Frame Matrix

Every WSS frame uses a closed `camelCase` JSON envelope (`deny_unknown_fields`):
`{ v, kind, messageId, workerId, slotId?, sentAtMs, replyTo?, payload }`.
Frames are capped at 512 KiB; inventory payloads are capped at 256 KiB and 256 Slots. The matrix is exactly these 9 kinds.

| Kind | Direction | Purpose |
| --- | --- | --- |
| `worker.hello` | Worker → Hub | Present `workerId`, current inventory (host, Slots, Executors, capabilities), and locally retained non-terminal Task IDs. |
| `hub.welcome` | Hub → Worker | Confirm `hubId`, `workerId`, and heartbeat/lease timings (fixed 5 s / 15 s). |
| `worker.heartbeat` / `hub.heartbeat_ack` | Bidirectional | Connection liveness keepalive (does not resend full inventory). |
| `hub.wakeup` | Hub → Worker | Hint that one `queued` Task may be claimable (`taskId`, `eligibleSlotIds`); reserves nothing and creates no claim. |
| `task.cancel` | Hub → Worker | Request cancellation of a Task (`taskId`). |
| `task.cancelled` / `task.cancelled_ack` | Bidirectional | Report Harness cancellation response (`confirmed`, `failed`, `uncertain`, `unsupported`); idempotent ACK by `taskId`. |
| `worker.bye` | Worker → Hub | Graceful disconnect notice. |

### Representative Frame Example

```json
{
  "v": "myrlet.worker/1",
  "kind": "hub.wakeup",
  "messageId": "msg_wakeup",
  "workerId": "wkr_01",
  "sentAtMs": 1010,
  "payload": { "taskId": "task_01", "eligibleSlotIds": ["slot-a"] }
}
```

## Task Handoff and Idempotency

```text
Hub commits the claim ─> replies ClaimTaskResponse
  └─> Worker: register taskId durably ─> Adapter.submit()
                 ├─ Watch local Progress file ─> HTTP POST /progress (first accepted ─> start evidence)
                 ├─ Poll local Markdown Result ─> HTTP POST /result (Option Some = set, None = clear)
                 ├─ Tail Harness stdout ─> HTTP POST /activity (Tool Calls + Summary)
                 └─ Observe end of Harness process group ─> HTTP POST /finish (Task ─> finished)
```

- **No offer to release**: because the Worker claims after it has already chosen a Slot, there is no pre-send rollback. A claim either commits or loses the race.
- **Worker never reruns Hub policy**: the Worker checks only its authenticated connection, Task readiness, and presence of the configured Adapter—never capacity or Hub capability matching.
- **No duplicate execution**: Worker durably writes the Task record **before** invoking `Adapter.submit()`. A replayed claim reply for an existing Task is ignored.
- **Post-registration failure stays unreported**: A local submission/start failure *after* durable registration leaves the Task `dispatched`; Worker never fabricates a failure verdict or silently requeues/resubmits.
- **No `offer_acceptance_overdue` timer fencing**: because Progress is optional, Hub must never fence a Task merely because no Progress arrived within a timeout.

## Restart Recovery

A Worker that restarts after a crash (or a normal restart) runs recovery **before** accepting new claims:

- **Local index**: The Worker loads its non-terminal per-Task records once at startup and writes through on every change. Slot selection, report flushes, and cancels never rescan disk.
- **Process identity**: `executionRef` in `task.json` encodes the boot ID, the process-group ID, and the group leader's start time. Recovery compares these against the live system.
- **Recovery on start**:
  - process group gone: handling ended (report Finish, or a `confirmed` cancel);
  - leader alive with a matching start time: re-adopt it. Cancel signals the group, and the Worker polls for the group to disappear before reporting Finish;
  - anything else: `uncertain`, and the group is never signalled.
- **Pending cancels**: `worker.hello` lists the Worker's retained Task IDs, so the Hub replays unacknowledged `task.cancel` while handling `hello`.
- **Flush**: The Worker flushes unacknowledged HTTP Progress/Result/Finish (guarded against concurrent duplicate finish posts) and WSS cancel reports. It never blindly resubmits.
- **Slot release**: A Slot is free once its Task's Finish is acked, or its cancel is acked with any `CancelState`. A Slot is never leaked by a Worker crash.

## Non-Invasive Harness Adapters, Progress, and Result Files

Adapters are thin, non-invasive bridges over existing Harness interfaces (preference order: native SDK/API → native event callbacks → CLI / structured output → external process bridge). Initial V1 targets are **Claude Code**, **Codex**, **Pi**, and plain **Process**.

- **Strict 2-method common Adapter contract**: `submit(request)` and `cancel(execution_ref)` **only**.
- **Explicitly forbidden on the generic Adapter trait**: `capabilities()`, `validate()`, `inspect()`, `reconcile()`, `reattach()`, `resume_execution()`, and interactive `input()` / `steer()` / `follow_up()`. Capability differences stay honest and unsupported fields remain absent.
- **Short startup prompt**: Worker passes only minimal Task identification (`taskId` and prompt), the Task directory path, and the concrete `myrlet done <task-id>` command. Harnesses fetch extra Task context via the `myrlet` CLI when needed.
- **Per-Task layout**: The Worker creates `worker/tasks/<taskId>/` (`0700`) before launch and owns `task.json`. The Harness writes its own `progress.json` and `result.md`; its stdout is captured into `events.jsonl` and its stderr into `stderr.log`. See [Local runtime](local-runtime.md).
- **Progress file ownership**: Worker **never** creates, writes, or edits `progress.json`. The Harness optionally writes bounded JSON (`{ "text": "..." }`, unknown fields ignored, max 64 KiB file / 16 KiB text); Worker watches changes and relays them via Hub HTTP. Never make an extra LLM call to generate Progress.
- **Result file ownership**: Worker **never** creates, writes, or edits `result.md`. The Harness optionally writes one UTF-8 Markdown result (max 64 KiB); Worker polls it, classifies the reading, and reconciles the Hub copy by content hash. A missing file is `Absent`; a whitespace-only file is `Empty`; either clears the Hub copy. A symlinked, group/world-accessible, oversized, non-UTF-8, or partially written file is `Unreadable` and **never** clears it. Result sync is independent of Progress and Finish, and never invokes the Harness again.
- **`done` and end of handling**: The Harness may call `myrlet done <task-id>` as its last command; the signal is optional, repeatable, and idempotent. It tells the local Worker that handling finished and requests Result reconciliation, but never terminates the Harness. Worker-observed end of the Harness process group remains the authority for Finish; if `done` is omitted, end of the process group still triggers the final sync and Finish.
- **Zero intrusion**: Never patch/fork a Harness, inject hooks/extensions/MCP servers, rewrite repo files (`AGENTS.md`, `CLAUDE.md`, `.mcp.json`), or manage Harness Sessions, Workspaces, or Provider Credentials.
- **End detection & cancellation**: Worker detects end of handling locally (e.g., end of the Harness process group or backend turn-end) and posts HTTP `/finish` without judging success or failure. `cancel(execution_ref)` signals the process group / native interrupt and relays what the backend answered without claiming physical termination of external side effects.

### Activity Capture

Myrlet reads a Harness's own structured stdout to show what it did. This is a read of the Harness's native output, not an injection.

- **Launch flags**: claude `-p --output-format stream-json --verbose`; codex `exec --json`; pi `-p --mode json`. stdin is `/dev/null` (in local captures codex errors and pi hangs otherwise). The Process executor is unchanged.
- **Files, not pipes**: stdout is written to `events.jsonl` and stderr to `stderr.log` in the Task directory, so a Worker crash never breaks the Harness.
- **Parsing**: The Worker tails `events.jsonl` (offset persisted in `task.json`, resumed after restart) and maps each Harness's events into `ToolCall { name, input, output, isError }` and `Summary { text }`. Capture is best-effort for display: no timestamps are recorded, start/end pairing is not strict, and unparsable lines are skipped. Sources: claude pairs `tool_use` and `tool_result` blocks and takes the final `result` event as the Summary; codex uses `item.started` / `item.completed` and the last `agent_message`; pi uses `tool_execution_start` / `tool_execution_end` and the last assistant message.
- **Upload**: append-only with a Worker-assigned `seq` via `POST /v1/worker/tasks/{taskId}/activity` (`{ toolCalls: [...], harnessSummary? }`), idempotent by `(taskId, seq)`. The Worker uploads the Harness Summary as `harnessSummary` with the final flush and posts Finish after it.
- **Rules**: a Summary never replaces a Result (clients show the Result, else the Summary). Activity never changes Task status and is not a verdict.

## Worker Local State, Control Socket, and Shutdown

- Worker uses **one lightweight local store** under `MYRLET_HOME/worker/tasks/<taskId>/task.json` (atomic per-Task JSON, loaded into an in-memory index) for task correlation, pending finish/cancel/result intent, and the last content hashes and activity offset reconciled with the Hub. There is no separate state, progress, results, or inventory directory.
- **Local control socket** (`worker/control.sock`, mode `0600`): the `myrlet done` and `myrlet result check/sync/status <task-id>` commands write one JSON request line here and read one `LocalReply`. Every such operation names its actual Task ID; the Worker resolves its own recorded paths and rejects an ID it never registered. A late or duplicate command for an old Task therefore cannot affect a newer Task on the same Slot.
- On `SIGTERM` / `SIGINT`, Worker closes WSS, stops admitting claims, drains active work up to `MYRLET_WORKER_SHUTDOWN_TIMEOUT_MS` (default 30 s), reaps owned Unix process groups where applicable, and exits without fabricating `finished` reports.
