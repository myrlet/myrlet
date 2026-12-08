# Worker Protocol and Execution

Workers initiate authenticated **WSS** connections to Hub so Workers behind NAT/firewalls require no inbound ports.

**Channel split:**
- **WSS** carries handshake, heartbeats, **wakeup hints**, `task.cancel` commands/responses, and [live Harness control](#live-harness-control).
- **Hub HTTP** carries **claims** (`POST /v1/workers/claim`), Harness-authored **Progress** (`POST /v1/worker/tasks/{taskId}/progress`), the latest Markdown **Result** (`POST/GET /v1/worker/tasks/{taskId}/result`), Worker-reported **Finish** (`POST /v1/worker/tasks/{taskId}/finish`), **Activity** (`POST /v1/worker/tasks/{taskId}/activity`), and Worker-mediated **Deliverable** Artifact/Link writes.
- **CLI (`myrlet`)** is the **only** supported channel for a Harness to inspect or operate on Myrlet Tasks. Harnesses never connect to Worker WSS or Hub internals directly. Execution-local commands (`context`, `progress`, `result`, `attach`/`detach`, `link`/`unlink`, and `done`) reach the Worker's local control socket; they never talk to the Hub directly.

The HTTP request/response shapes for claims and reporting live in [Hub API](hub-api.md). Harness adapters, Progress/Result files, and activity capture live in [Harness integration](harness-integration.md).

## Worker Topology, Enrollment, and Inventory

- **One Worker per `MYRLET_HOME`**: Each Worker deployment has one stable `workerId` (`wkr_` + 12 Crockford Base32 chars, cryptographically random, never derived from hardware/MAC). Slots are internal concurrency targets inside one Worker—do not create multiple Workers merely for multiple Harnesses or concurrent Tasks. The Worker holds an exclusive `MYRLET_HOME/worker/worker.lock` for its process lifetime, so a second Worker cannot run on the same home (see [Storage — Single-instance locks](storage.md#single-instance-locks)).
- **Shared Agent authority**: Every Agent/Harness started within a Worker uses that Worker's Myrlet identity and credential, with its Hub-assigned `worker` or `owner` tier. Agent IDs and Harness/session identifiers are observational metadata only; they cannot authenticate or narrow the Worker's authority. Owner may read Agent runtime state only to the extent the Worker reports it. Myrlet does not define a separate Agent-state WSS frame or report a separate Harness-private subagent/Session inventory; richer Agent telemetry requires a separate approved protocol contract. See [Authorization — Principals and permission tiers](authorization.md#principals-and-permission-tiers).
- **No environment probing**: The Worker reports only its configured inventory (`slots`, `capabilities`, and ordered `executors` with their kinds and advisory `models` lists); it sends no host facts. Worker Core **never** probes, installs, upgrades, or manages toolchains, SDKs, or Harness binaries/profiles.
- **Single-step pairing**:
  1. Admin issues a short-lived one-time code via `POST /v1/enrollment-codes`.
  2. Worker redeems it via `POST /v1/pair` and receives `{ hubId, workerId, credential }` in one step.
  3. Hub stores only the credential's SHA-256 verifier; Worker writes `worker/credentials.json` atomically (`0600`).
  4. Worker connects over WSS and presents its inventory (`slots`, `capabilities`, ordered `executors` with their kinds and advisory `models` lists) in `worker.hello`.
- Credential rotation (`rotate`) and revocation (`revoke`) close the Worker's active WSS session.

Pairing, credential, and trust-gate rules live in [Authorization — Pairing and Worker credentials](authorization.md#pairing-and-worker-credentials) and [Authorization — Worker trust and approval](authorization.md#worker-trust-and-approval).

## Scheduling-Change Reload

The Worker watches its local `worker.yaml` and validates a replacement before activating it. An invalid edit keeps the last valid runtime configuration and reports a local diagnostic. For a valid scheduling change (Slots, capabilities, Executor kinds, or an Executor's `models` list) the Worker reconnects its WSS session; the new `worker.hello` carries the new inventory, which the Hub stores as the latest report before sending `hub.welcome`, and it takes effect immediately. In-flight work is unaffected. An edit that changes no reported fact requires no reconnect: an updated `shutdownTimeoutMs` applies to the next Worker shutdown, and updated Executor `path` / `args` / `sessionDir` apply to newly started Tasks. `hub` and `hubCaFile` take effect only after the Worker restarts. A reload never writes `worker.yaml`, installs a Harness, or restarts one, and never strands a running execution.

Configuration changes arrive only by reconnect. There is no separate inventory frame or exchange, no pause-until-ack, and no revision number. The approval gate itself is owned by [Authorization](authorization.md#worker-trust-and-approval).

## Wakeup and Claim

1. For a `queued` Task whose dependencies are all `finished`, the Hub selects one online, approved, and unrevoked Worker with `slots > 0` whose reported capabilities include every Task `requiredCapabilities` entry. It sends `hub.wakeup { taskId }`. The first hint honors the soft preferences in this order: `preferredWorkerId`, then a Worker whose Hub-stored `roles` include `preferredRole`, then a Worker whose reported inventory includes `preferredExecutorKind`, then Worker ID order. The bounded periodic scan rotates subsequent hints in Worker ID order while the Task remains queued, and advances through the queued Tasks in stable `(createdAtMs, id)` order one bounded page per pass, wrapping to the oldest page when the queue is exhausted, so an ineligible prefix cannot starve a later eligible Task. Scan position and rotation are held in memory.
2. The hint leaves the Task queued and creates neither a reservation nor a claim. The Worker takes any locally free Slot and explicitly claims with the Task ID, Slot ID, and optional Executor kind (`POST /v1/workers/claim`).
3. Before committing the claim the Hub atomically rechecks approval, a live Worker connection, readiness, Slot range (`slot-1`…`slot-N`), capability and Executor-kind fit, and claim uniqueness. Approving a Worker triggers a wakeup pass for queued Tasks. The Worker keeps an unanswered claim in memory and retries the same Task and Slot after reconnect. The Hub returns the same claimed Task to its original Worker and Slot only while it is still dispatched; a terminal claim replay returns the error defined in [Hub API — Claiming a Task](hub-api.md#claiming-a-task).
4. The winning Worker durably registers `taskId` in its per-Task directory before invoking the Harness. A replay for a registered Task does not invoke the Harness again. If the Worker process itself is lost before registration, the Hub retains the claim and exposes the outstanding Task.

Slot range and Capability are hard constraints. `preferredWorkerId`, `preferredRole`, and `preferredExecutorKind` are soft preferences that never block a claim.

## Current Connection

- The Hub keeps each Worker's **current WSS connection in memory**. Frames from a superseded connection are dropped and that connection is closed.
- `hub.welcome` carries a random opaque `connectionId` that exists only in Hub memory: it is never persisted, never ordered, and needs no resync.
- Every Worker HTTP write — `POST /v1/workers/claim`, all `POST /v1/worker/tasks/{taskId}/progress|result|finish|activity` routes, the archive `chunks` and `finalize` routes, and every Deliverable `artifacts` and `links` route — MUST send `Myrlet-Connection-Id: <connectionId>`. The Hub accepts the write only when the value equals that Worker's current connection and otherwise returns `409 StaleWrite`. After a reconnect the Worker retries with the new token. This isolates a superseded process that shares a copied credential. `GET /v1/worker/tasks/{taskId}/result` is a read and needs no token. `observedAtMs` orders observations across connections; stale observations are rejected as described in [Hub API](hub-api.md), without forcing a reconnect.
- **Lease**: the Hub marks a Worker offline when it receives no Worker frame within the lease TTL; the Worker reconnects when it receives no Hub frame within the lease TTL. Missing heartbeats **never prove execution stopped**. Heartbeat interval and lease TTL are fixed constants (see [Storage and configuration](storage.md#fixed-constants)); neither is configurable.
- A Worker MUST disconnect and stop connecting with an error when `hub.welcome.hubId` or `workerId` differs from the binding in its credential. An identity mismatch is not a transient network failure.
- If one credential is copied to two hosts, the newest connection wins, the Hub logs the repeated replacement, and the superseded process's writes are rejected by the connection-token check.

## Minimal WSS Frame Matrix

Every WSS frame uses a closed `camelCase` JSON envelope (`deny_unknown_fields`):
`{ v, kind, messageId, workerId, slotId?, sentAtMs, replyTo?, payload }`.
Frames are capped at 512 KiB; inventory payloads are capped at 256 KiB with at most 256 Slots, and each Executor may advertise at most 32 models of 128 UTF-8 bytes each (see [Storage and configuration](storage.md#fixed-constants)). The matrix is closed to these eleven kinds: the nine base kinds plus the one [live control](#live-harness-control) request/reply pair. No other frame kind is accepted.

| Kind | Direction | Purpose |
| --- | --- | --- |
| `worker.hello` | Worker → Hub | Present `workerId`, current inventory (`slots`, `capabilities`, ordered `executors` with kinds and advisory `models`), and locally retained non-terminal Task IDs. |
| `hub.welcome` | Hub → Worker | Provide `hubId`, `workerId`, the in-memory `connectionId`, and heartbeat/lease timings (fixed 5 s / 15 s). |
| `worker.heartbeat` / `hub.heartbeat_ack` | Bidirectional | Connection liveness keepalive (does not resend full inventory). |
| `hub.wakeup` | Hub → Worker | Hint that one `queued` Task may be claimable (`taskId`); reserves nothing and creates no claim. |
| `task.cancel` | Hub → Worker | Request cancellation of a Task (`taskId`). |
| `task.cancelled` / `task.cancelled_ack` | Bidirectional | Report Harness cancellation response (`confirmed`, `failed`, `uncertain`, `unsupported`); idempotent ACK by `taskId`. |
| `worker.bye` | Worker → Hub | Graceful disconnect notice. |
| `task.control` | Hub → Worker | One live control request (`taskId`, `requestId`, `operation`, optional `message` / `delivery`) for the Worker's claimed Task. See [Live Harness Control](#live-harness-control). |
| `task.control_result` | Worker → Hub | The correlated answer (`taskId`, `requestId`, `operation`, `outcome`, optional `delivery`, `reason`, live `state`). |

### Representative Frame Example

```json
{
  "v": "myrlet.worker/1",
  "kind": "hub.wakeup",
  "messageId": "msg_wakeup",
  "workerId": "wkr_01",
  "sentAtMs": 1010,
  "payload": { "taskId": "task_01" }
}
```

## Live Harness Control

Client controls are authorized by the Hub using existing Task write authority; only the current claiming Worker receives them, and only for its matching dispatched Task and live native execution. Pause, Resume and Append Message share one correlated request/reply envelope over the existing Worker connection; a live status read uses the same envelope. There are no per-operation frames, queues or persisted control records. Native user-input requests are deferred (see [Interactive execution](harness-integration.md#interactive-execution)).

**Client surface.** `POST /v1/tasks/{id}/control` carries `TaskControlRequest { requestId, operation: pause|resume|append, message?, delivery?: steer|followUp }`; `GET /v1/tasks/{id}/control` is the live status read. Both answer `200` with `TaskControlReply { taskId, requestId, operation, outcome, delivery?, reason?, state? }`; authentication, visibility and malformed input keep their ordinary HTTP errors. Shapes are owned by [Hub API — Live Task control](hub-api.md#live-task-control).

**Relay.** The Hub validates authority and shape, then forwards one `task.control` frame only on the claiming Worker's current connection and waits a bounded [control reply timeout](storage.md#fixed-constants) for the `task.control_result` whose envelope `replyTo` equals the request frame's `messageId` and whose `taskId`, `requestId` and `operation` match, from that same connection. The Hub relays at most one outstanding mutating request and one status read per Task, and a fixed small number per Worker; a status read never makes a mutating request busy, and another request for a busy slot is `rejected` (`controlBusy`). The pending entry lives only in Hub memory and is dropped when answered, timed out, or the connection changes; a frame whose pending entry is already gone is discarded before it is written to the socket, so a request the Client already saw as `uncertain` is never delivered late. A frame that cannot be queued answers `unavailable` (`workerOffline`), because nothing was sent.

| Outcome | Meaning |
| --- | --- |
| `accepted` | The Worker or the native Harness took the operation. For Append, `delivery` states native steering or a queued follow-up; reason `heldByWorker` marks a follow-up the Worker holds for a later turn (lost if the Worker restarts). Pause on Codex carries `toolsMayContinue`. Accepted never means consumed. |
| `rejected` | Invalid for the current condition (`taskNotDispatched`, `closing`, `notPaused`, `alreadyPaused`, `pausePending`, `noActiveTurn`, `waitExpired`, `queueFull`, `controlBusy`, `requestIdReused`); nothing was sent natively. |
| `unsupported` | The Executor or Harness does not offer the operation or delivery (`notInteractive`, `notSupported`). |
| `unavailable` | No live native control channel is reachable (`workerOffline`, `noLiveExecution`, `controlChannelLost`); nothing was sent natively. |
| `uncertain` | The request may or may not have taken effect (`replyTimeout`, `connectionChanged`, `interruptUnconfirmed`, `nativeDeliveryUnknown`, `requestInFlight`) or the Harness refused it after delivery (`nativeRejected`). It is never retried automatically. |

**Correlation and staleness.** `requestId` is Client-chosen (`[A-Za-z0-9_-]`, 1–64) and keyed by Task. The Worker registers each mutating request ID before any native write and keeps a bounded window (the most recent 128) of request IDs with an operation fingerprint for the life of the native execution: repeating the same request with the same ID returns the recorded answer (or `uncertain` `requestInFlight` while the first is still being processed) and never applies twice; the same ID with a different operation or message is `rejected` (`requestIdReused`). Status reads are not recorded. A frame from a superseded connection is never processed, a request for a Task the Worker does not hold live is `unavailable`, and a reply is accepted only on the connection the request was sent on. There is no offline command queue.

**Worker handling.** The Worker answers each request from a per-Task task off the session loop, so a slow native confirmation never delays heartbeats, cancellation or other Tasks; it holds no lock that cancellation needs while waiting. Every native wait is bounded by the [native control bound](storage.md#fixed-constants); the runtime gives up on the Adapter 500 ms after that bound, still below the Hub's reply timeout. The Worker persists any wait deadline carried by the answer in the local Task record before sending `task.control_result`.

**Ordering with handling end.** The Worker serializes control acceptance, native settlement, wait expiry and final cleanup per execution as defined in [Interactive execution](harness-integration.md#interactive-execution). Once closing starts, only existing cancellation is accepted.

**State.** `state` reports the transient condition the Worker observed after the request: `capabilities`, `condition` (`running`, `pausing`, `paused`, `closing`), `turnActive`, `waitDeadlineMs` (Worker clock) with `waitRemainingMs`, `queuedMessages` (in the Harness's own queue) and `heldMessages` (held by the Worker). It is not a Task state and is never persisted by the Hub, written to the durable event log, or carried in the Global Snapshot. Clients refresh it with the live status read.

## Task Handoff and Idempotency

```text
Hub commits the claim ─> replies ClaimTaskResponse
  └─> Worker: register taskId durably ─> Adapter.submit()
                 ├─ Local progress request or fallback poll ─> reconcile ─> HTTP POST /progress
                 ├─ Poll local Markdown Result ─> HTTP POST /result (Option Some = set, None = clear)
                 ├─ Tail Harness stdout ─> HTTP POST /activity (run + Activity items + Summary)
                 ├─ Explicit Deliverable CLI ─> local socket ─> HTTP Artifact/Link reporting
                 └─ Observe end of Harness process group ─> HTTP POST /finish (Task ─> finished)
```

- **No offer to release**: because the Worker claims after it has already chosen a Slot, there is no pre-send rollback. A claim either commits or loses the race.
- **Worker never reruns Hub policy**: the Worker checks only its authenticated connection, Task readiness, and presence of the requested Adapter—never capacity or Hub capability matching.
- **No duplicate execution**: Worker durably writes the Task record **before** invoking `Adapter.submit()`. A replayed claim reply for an existing Task is ignored.
- **Post-registration start failure converges as Finish**: If the local `Adapter.submit()` fails after durable registration (for example the Harness binary is missing or cannot start), the Worker keeps the claim, records the start failure as a local diagnostic on the per-Task record, and reports handling ended through the ordinary `/finish` path — never as a success/failure verdict and never by re-submitting. No Harness received the startup prompt, so neither an Activity timeline nor a raw archive is uploaded for that Task, and the Slot is released once the group is observed gone or the Finish is acknowledged.
- **No `offer_acceptance_overdue` timer fencing**: because Progress is optional, Hub must never fence a Task merely because no Progress arrived within a timeout.

## Restart Recovery

A Worker that restarts after a crash (or a normal restart) runs recovery **before** accepting new claims:

- **Local index**: The Worker loads its non-terminal per-Task records once at startup and writes through on every change. Slot selection, report flushes, and cancels never rescan disk.
- **Process identity**: `executionRef` in `task.json` encodes the boot ID, the process-group ID, and the group leader's start time. Recovery compares these against the live system. See [Storage — Worker per-Task directory](storage.md#worker-per-task-directory-and-taskjson).
- **Recovery on start**:
  - process group gone: handling ended (report Finish, or a `confirmed` cancel);
  - leader alive with a matching start time: re-adopt process identity for observation and cancellation. The native control channel is the Worker-held stdin pipe and is never recoverable after a Worker restart, so live control answers `unavailable` (`controlChannelLost`). Because control can never be recovered, every re-adopted interactive Harness execution is safely ended at once through the existing proven-group termination, then converges Finish; messages the previous Worker process held are lost and are not resubmitted. Cancel signals the group, and the Worker polls for the group to disappear before reporting Finish;
  - anything else: `uncertain`, and the group is never signalled.
- **Pending cancels**: `worker.hello` lists the Worker's retained Task IDs, so the Hub replays unacknowledged `task.cancel` while handling `hello`. A live `task.cancel` that cannot be queued because the connection's bounded outbound queue is full causes the Hub to drop that exact current connection; the Worker reconnects and the same `hello` replay delivers the durable cancellation instead of the frame being silently lost. The replay is bounded (10 s) and stops immediately when a newer connection supersedes it; a Store read or socket failure closes the session instead of admitting it, so the next `hello` retries the durable replay. No cancellation queue or retry scheduler exists.
- **Flush**: The Worker flushes unacknowledged HTTP Progress/Result/Finish/Deliverable writes (guarded against concurrent duplicate finish posts) and WSS cancel reports. It never blindly resubmits.
- **Bounded interactive waiting**: start the fixed [interactive wait limit](storage.md#fixed-constants) when a Pause is sent to the Harness (not when it is confirmed), so an unconfirmed interruption cannot hold the Slot indefinitely. The Worker runtime alone owns the expiry timer and ends the execution through the cancellation path. The Task's execution timeout may end handling earlier. Persist the active deadline in the existing local Task record before exposing the wait; duplicate observations, Worker restart and Hub reconnect do not extend it. If that write fails, the Worker still arms the same bound in memory and answers `uncertain`; the durable copy is retried by the next control answer or status read, and a Worker restart ends every re-adopted interactive execution, so an in-memory-only bound cannot outlive its owner. The persisted deadline follows the live control state on every answer and status read: an answer without a live state is followed by a status read, and expiry re-reads the live state first. Clear the deadline only when the live state shows the execution running again (native continuation accepted or observed) or handling is observed ended. Serialize continuation and expiry: at or after the deadline no new Resume may be accepted; stop the owned execution, even if an earlier control is still uncertain. On expiry converge Finish using existing safety rules. Do not reopen a terminal Task or automatically re-claim; a later continuation is a new Task with an optional preferred Session.
- **Slot release**: A Slot is free only once its Task's Finish is acked, or once the Worker has itself observed the original process group gone (`confirmed`). An acknowledged `failed` or `uncertain` cancel never frees it; the Worker keeps probing and frees the Slot as soon as the group is observed gone, including after an operator kills it by hand. A Slot whose execution can never be shown to have ended stays occupied.

## Worker Local State, Control Socket, and Shutdown

- Worker uses **one lightweight local store** under `MYRLET_HOME/worker/tasks/<taskId>/task.json` (atomic per-Task JSON, loaded into an in-memory index) for task correlation, the claimed `TaskDefinition` and the first-claim Context snapshot (`claimContextSnapshot`), pending Progress/Finish/cancel/Result/Deliverable intent, staged Artifact references, and the last content hashes, the activity `events.jsonl` read offset, and the last uploaded Activity `seq` reconciled with the Hub. There is no separate state, progress, results, or inventory directory. See [Storage — Worker per-Task directory](storage.md#worker-per-task-directory-and-taskjson).
- **Local control socket** (`worker/control.sock`, mode `0600`): execution-local CLI commands write one JSON request line here and read one `LocalReply`. Every operation names its actual Task ID; the Worker resolves its own recorded Task and rejects an ID it never registered. `myrlet context <task-id>` returns the complete Hub, Space, Worker, and Task Context from the first-claim snapshot and the claimed definition; it never rereads mutable Hub state, never paginates, and rejects a reply over the 256 KiB local bound. The snapshot survives Worker restart and remains readable while the Hub is unreachable. Deliverable CLI operations use this same socket and LocalReply boundary; their command surface is owned by [Deliverables](deliverables.md). A late or duplicate command for an old Task therefore cannot affect a newer Task on the same Slot. The reply format and budget rules are owned by [Scoped Prompts and Context](context.md#context).
- On `SIGTERM` / `SIGINT`, Worker closes WSS, stops admitting claims, drains active work up to `shutdownTimeoutMs` in `worker.yaml` (default 30 s per [Overridable defaults](storage.md#overridable-defaults)), reaps owned Unix process groups where applicable, and exits without fabricating `finished` reports.

### Drain mode

`SIGUSR1` puts a running Worker into **drain** without exiting it. In drain the Worker:

- ignores every incoming `hub.wakeup` and admits no new claim, so it takes no new work;
- keeps its WSS session, heartbeats, and cancellation handling, so it stays online and reachable for its already-claimed Tasks;
- lets every currently running Slot finish its execution and converge its Progress, Result, Deliverable, Activity, and Finish reports normally.

Drain is in-memory and process-lifetime only: it is never persisted, never reported in `worker.hello`, and a restart clears it. It is a lighter operator step than shutdown for retiring a Worker from rotation while its in-flight work completes. An operator who wants the Worker to stop entirely still sends `SIGTERM` / `SIGINT`.

### Progress sync

`myrlet progress <task-id>` sends one JSON line, for example `{"operation":"progress_sync","taskId":"task_01"}`, through the local control socket. The CLI supplies neither a file path nor a report body. The Worker reads its recorded Progress path, applies the [Progress validation and normalization rules](harness-integration.md#progress-steps), compares the normalized value, and sends a changed snapshot through the existing [Worker HTTP endpoint](hub-api.md#worker-progress-result-finish-activity-deliverable-and-archive-reporting-http). The command, fallback poll, reconnect flush, and restart recovery all enter the same serialized per-Task reconciliation. A low-frequency fallback poll covers missed commands and unavailable sockets.

The existing `LocalReply` separates three observations. `localReceipt` records local handling of the request; `outcome` states whether the file was missing or invalid, unchanged and confirmed, or valid with delivery pending or confirmed. `hubConfirmed` is true only for the current normalized value with a known Hub acknowledgement (including an unchanged, previously confirmed value). A valid report awaiting delivery is pending and unconfirmed. On invalid input the outcome identifies the validation failure and the Worker makes no Hub write. If the socket is unavailable there is no local receipt; the Harness can retry the command after the write. Sync never requests Finish.

Repeated notifications for the same snapshot coalesce. Persist pending sync intent and the observation stamp and hash for an outstanding write in the existing per-Task record before sending. Advance the confirmed hash only after acknowledgement. On transport failure, reconnect or Worker restart, reread the local file. Replay the same pending snapshot with the same stamp to recover a lost acknowledgement; send a newer valid value with a newer stamp, even if it matches an older confirmed hash. Defer on missing or invalid input, preserving pending intent and the last accepted Hub value. A valid explicit empty plan follows the same write and retry rules as any other snapshot.

### Deliverable local operations

The execution-local Artifact and Link commands (`attach`, `detach`, `link`, `unlink`) are defined by [Deliverables](deliverables.md). They use the existing control socket and LocalReply boundary, name the registered Task ID, and never expose Hub credentials to the Harness.

The CLI resolves an Artifact path relative to the Harness's current working directory. The Worker validates that the source is a readable regular file and not a symlink, then stages a private copy and persists the pending Deliverable intent before returning a local receipt. Hub upload, chunk acknowledgement, integrity verification, and Link retry semantics are owned by [Hub API](hub-api.md) and [Deliverables](deliverables.md). Storage owns the exact staging path and cleanup gate; a Task directory remains until no Deliverable operation or staged Artifact is outstanding.
