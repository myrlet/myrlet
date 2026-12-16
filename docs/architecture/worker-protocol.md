# Worker Protocol and Execution

Workers initiate authenticated **WSS** connections to Hub so Workers behind NAT/firewalls require no inbound ports.

**Channel split:**
- **WSS** carries handshake, heartbeats, **wakeup hints**, `task.cancel` commands/responses, and [live Harness control](#live-harness-control).
- **Hub HTTP** carries **claims** (`POST /v1/worker/claim`), Worker **resource metric samples** (`POST /v1/worker/metrics`), Harness-authored **round Progress** (`POST /v1/worker/tasks/{taskId}/progress`), the latest Markdown **Task Result** (`POST/GET /v1/worker/tasks/{taskId}/result`), ordered **lifecycle reports** (`POST /v1/worker/tasks/{id}/lifecycle`), **Activity** (`POST /v1/worker/tasks/{taskId}/activity`), and Worker-mediated **Deliverable** Artifact/Link writes.
- **CLI (`myrlet`)** is the **only** supported channel for a Harness to inspect or operate on Myrlet Tasks. Harnesses never connect to Worker WSS or Hub internals directly. Execution-local commands (`context`, `progress`, `result`, `attach`/`detach`, `link`/`unlink`, and `done`) reach the Worker's local control socket; they never talk to the Hub directly.

The HTTP request/response shapes for claims and reporting live in [Hub API](hub-api.md). Harness adapters, Round-scoped Progress/Result files, and activity capture live in [Harness integration](harness-integration.md).

## Worker Topology, Enrollment, and Inventory

- **One Worker per `MYRLET_HOME`**: Each Worker deployment has one stable `workerId` (16 Crockford Base32 characters, 80 cryptographically random bits, never derived from hardware/MAC). Slots are internal concurrency targets inside one Worker—do not create multiple Workers merely for multiple Harnesses or concurrent Tasks. The Worker holds an exclusive `MYRLET_HOME/worker/worker.lock` for its process lifetime, so a second Worker cannot run on the same home (see [Storage — Single-instance locks](storage.md#single-instance-locks)).
- **Shared Agent authority**: Every Agent/Harness started within a Worker runs under that Worker's OS identity and shares its Myrlet authority, with the Hub-assigned `worker` or `owner` tier. It has no separate credential and receives no credential injected into its environment; the Worker daemon holds the Hub credential and performs Hub authentication for the execution-local commands. Agent IDs and Harness/session identifiers are observational metadata only; they cannot authenticate or narrow the Worker's authority. Owner may read Agent runtime state only to the extent the Worker reports it. Myrlet does not define a separate Agent-state WSS frame or report a separate Harness-private subagent/Session inventory; richer Agent telemetry requires a separate approved protocol contract. The non-injection-versus-filesystem-access boundary is owned by [Authorization — Non-Invasive Harness Boundary](authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox). See [Authorization — Principals and permission tiers](authorization.md#principals-and-permission-tiers).
- **No environment probing**: The Worker reports only its configured inventory (`slots`, `capabilities`, and ordered `executors` with their kinds and advisory `models` lists); it sends no host facts. Worker Core **never** probes, installs, upgrades, or manages toolchains, SDKs, or Harness binaries/profiles.
- **Single-step pairing**:
  1. Admin issues a short-lived one-time code via `POST /v1/enrollment-codes`.
  2. Worker redeems it via `POST /v1/worker/pair` and receives `{ workerId, credential }` in one step.
  3. Hub stores only the credential's SHA-256 verifier; Worker writes `worker/credentials.json` atomically (`0600`).
  4. Worker connects over WSS and presents its inventory (`slots`, `capabilities`, ordered `executors` with their kinds and advisory `models` lists) in `worker.hello`.
- Credential rotation (`rotate`) and revocation (`revoke`) close the Worker's active WSS session.

Pairing, credential, and trust-gate rules live in [Authorization — Pairing and Worker credentials](authorization.md#pairing-and-worker-credentials) and [Authorization — Worker trust and approval](authorization.md#worker-trust-and-approval).

## Startup configuration

Load and validate `worker.yaml` once at startup. Invalid configuration prevents startup. To change local executors, inventory, TLS, or shutdown settings, validate, drain, and restart the Worker. Each new connection reports the startup inventory. Hub-managed identity, approval, roles, credentials and permissions have their own lifecycle under [Authorization](authorization.md#worker-trust-and-approval).

## Wakeup and Claim

1. For a `queued` Task whose dependency conditions are all satisfied, the Hub selects one online, approved, and unrevoked Worker that holds `execute` (or `collaborate`) on the Task's [Space](spaces.md#worker-space-grants), has `slots > 0`, reports every required capability, and configures Executor kinds that satisfy the Task completion policy. It sends `hub.wakeup { taskId }`. A `draft` is never selected for wakeup or claim regardless of Worker availability, elapsed time, or satisfied dependencies. The first hint honors the soft preferences in this order: `preferredWorkerId`, then a Worker whose Hub-stored `roles` include `preferredRole`, then a Worker whose compatible configured Executor subset includes `preferredExecutorKind`, then Worker ID order. Incompatible kinds never influence this preference (for example, a preferred `process` has no effect for a manual Task). The bounded periodic scan rotates subsequent hints in Worker ID order while the Task remains queued, and advances through the queued Tasks in stable `(createdAtMs, id)` order one bounded page per pass, wrapping to the oldest page when the queue is exhausted, so an ineligible prefix cannot starve a later eligible Task. One background loop owns the scan position, rotation and refused-Context pairs in memory and forgets a Task once a complete sweep no longer finds it queued; commands, claims and Prompt or Task edits only signal it. A hint is an optimization, never an eligibility decision.
2. The hint leaves the Task queued and creates neither a reservation nor a claim. The Worker takes any locally free Slot and explicitly claims with the Task ID, Slot ID, and optional Executor kind (`POST /v1/worker/claim`).
3. Before committing the claim the Hub atomically rechecks approval, a live Worker connection, readiness, the Task Space's `execute` grant, Slot range (`slot-1`…`slot-N`), capability and Executor-kind fit, and claim uniqueness. An approved Worker without `execute` access is refused even when its capabilities match; a pending Worker is refused before grant evaluation. Approving a Worker triggers a wakeup pass for queued Tasks. The Worker keeps an unanswered claim in memory and retries the same Task and Slot after reconnect. The committed claim moves the Task to `starting` and retains one claim/Slot association across every later Round and Idle. The Hub returns the same claimed Task to its original Worker and Slot only while it is still claimed; a terminal claim replay returns the error defined in [Hub API — Claiming a Task](hub-api.md#claiming-a-task). Revoking a Space grant never releases or strands an existing claim; replay and lifecycle reporting continue for that claim.
4. The winning Worker durably registers `taskId` in its per-Task directory before invoking the Harness. A replay for a registered Task does not invoke the Harness again. If the Worker process itself is lost before registration, the Hub retains the claim and exposes the outstanding Task.

Slot range, Capability and completion-policy Executor compatibility are hard constraints. Manual completion filters configured kinds to `claude`, `codex` and `pi` before applying the preference/order; the Worker must have at least one compatible kind. Space `execute` access is a hard admission constraint, not a routing preference. The same configured eligibility predicate (online, approved, unrevoked, Space execute access, positive configured Slots, required capabilities, compatible Executor kind and queued/dependency readiness where applicable) governs wakeup, claim admission, `onlineEligibleWorkerCount` and Admin `claimableTaskIds`. The claim transaction is the final guard, additionally validating the specific Slot, claim uniqueness and requested Executor kind. No new scheduler abstraction or live-free-Slot inference. `preferredWorkerId`, `preferredRole`, and `preferredExecutorKind` are soft preferences that never block a claim.

## Current Connection

- The Hub keeps each Worker's **current WSS connection in memory**. Frames from a superseded connection are dropped and that connection is closed.
- `hub.welcome` carries a random opaque `connectionId` that exists only in Hub memory: it is never persisted, never ordered, and needs no resync.
- Every Worker HTTP write — `POST /v1/worker/claim`, `POST /v1/worker/metrics`, all `POST /v1/worker/tasks/{taskId}/progress|result|lifecycle|activity` routes, the archive `PUT` route, and every Deliverable `artifacts` and `links` route — MUST send `Myrlet-Connection-Id: <connectionId>`. The Hub accepts the write only when the value equals that Worker's current connection and otherwise returns `409 StaleWrite`. After a reconnect the Worker retries with the new token. This isolates a superseded process that shares a copied credential. `GET /v1/worker/tasks/{taskId}/result` is a read and needs no token. `observedAtMs` orders observations across connections; stale observations are rejected as described in [Hub API](hub-api.md), without forcing a reconnect.
- **Lease**: the Hub marks a Worker offline when it receives no Worker frame within the lease TTL; the Worker reconnects when it receives no Hub frame within the lease TTL. Missing heartbeats **never prove execution stopped**. Heartbeat interval and lease TTL are fixed constants (see [Storage and configuration](storage.md#fixed-constants)); neither is configurable.
- **Online and last seen**: online state is the current connection in Hub memory, never a stored timestamp. A heartbeat reads nothing from the Store. `lastSeenAtMs` is a display value only: the Hub stores it at admission, at most once per [last-seen persistence interval](storage.md#fixed-constants) while the connection stays current, and once more with the newest accepted heartbeat when the session ends. It never moves backwards, and after a Hub crash it may trail the real last heartbeat by up to that interval. It decides no lease, eligibility or claim.
- **Connection ageing**: on disconnection the Hub preserves the last confirmed lifecycle state and exposes connectivity and freshness separately. A stale `idle` is not proof of a reachable native control channel; no reconnect, heartbeat gap, or timeout infers termination, safe retry, successful cancellation or Slot release.
- A Worker MUST disconnect and stop connecting with an error when `hub.welcome.workerId` differs from the binding in its credential. A Worker identity mismatch is not a transient network failure.
- If one credential is copied to two hosts, the newest connection wins, the Hub logs the repeated replacement, and the superseded process's writes are rejected by the connection-token check.

## Worker Resource Metrics

Worker resource metrics are a Worker-scoped **append-only time series**, not a replaceable
latest-value cache. The Worker samples its execution boundary and reports over Hub HTTP; the
Hub owns every accepted historical sample and serves all metric reads locally. Opening,
refreshing, or polling a client never makes the Hub call a Worker, and collection continues
with no browser or client connected.

- **Cadence and freshness**: sample at the fixed [metric cadence](storage.md#fixed-constants) and
  report each sample promptly. Freshness is computed from the Hub's `acceptedAtMs` against the fixed
  freshness budget; it is `fresh`, `stale`, or `neverReported`, independent of online/offline
  connection state. `intervalMs` always records the actual elapsed measurement window, not merely the
  configured timer.
- **Boundary and units**: `scope` is `container`, `vm`, or `host` and identifies the boundary
  the measurements represent; host-wide values are never presented as process-only usage.
  CPU is reported in cores (`cpu.usageCores` over the measured interval and
  `cpu.capacityCores` when the effective capacity is known), memory and the `MYRLET_HOME`
  filesystem in bytes, and disk I/O in bytes per second only when attributable to the
  boundary. This phase excludes network, GPU, swap, load average, process counts, throttling,
  IOPS/latency, and per-process or per-Task attribution.
- **Honest unknown**: an unknown, unsupported, unbounded, or un-attributable value is `null`,
  never a fabricated zero. An observed zero is `0`. The first counter delta, a counter reset,
  and an unsupported platform reading produce `null` rates, not a fabricated rate or zero.
  Samples are raw observations, never an execution verdict or scheduling authority.
- **Best effort**. Sample independently of the control and report loops. Send one observation over the current connection. Drop it on error or while offline. Skip missed ticks. Do not persist pending samples or replay them after restart.
- **Ordering**. `sampleSeq` is the Worker clock in milliseconds, raised to at least the previous key plus one within this process. After a clock rollback and restart the newest display can remain stale until the clock catches up. The Hub keeps accepted history and ignores duplicate keys for the latest projection.
- **No WSS change**: metric reporting adds no frame kind. The closed [frame matrix](#minimal-wss-frame-matrix) is unchanged.

## Minimal WSS Frame Matrix

Every WSS frame uses a closed `camelCase` JSON envelope (`deny_unknown_fields`):
`{ kind, messageId, workerId, slotId?, sentAtMs, replyTo?, payload }`. The envelope carries no
protocol version field or negotiation: Hub and Worker are released together with one shared
project version.
Frames, inventory payloads, Slots, and advertised models are bounded by the fixed constants in
[Storage and configuration](storage.md#fixed-constants). The matrix is closed to these eleven kinds:
the nine base kinds plus the one [live control](#live-harness-control) request/reply pair. No other
frame kind is accepted.

| Kind | Direction | Purpose |
| --- | --- | --- |
| `worker.hello` | Worker → Hub | Present `workerId`, current inventory (`slots`, `capabilities`, ordered `executors` with kinds and advisory `models`), and locally retained non-terminal Task IDs. |
| `hub.welcome` | Hub → Worker | Provide `workerId`, the in-memory `connectionId`, and heartbeat/lease timings (fixed 5 s / 15 s). |
| `worker.heartbeat` / `hub.heartbeat_ack` | Bidirectional | Connection liveness keepalive (does not resend full inventory); Worker heartbeat may include the bounded [live control freshness observation](#live-control-freshness). |
| `hub.wakeup` | Hub → Worker | Hint that one `queued` Task may be claimable (`taskId`); reserves nothing and creates no claim. |
| `task.cancel` | Hub → Worker | Request cancellation of a Task (`taskId`). |
| `task.cancelled` / `task.cancelled_ack` | Bidirectional | Report Harness cancellation response (`confirmed`, `failed`, `uncertain`, `unsupported`); idempotent ACK by `taskId`. |
| `worker.bye` | Worker → Hub | Graceful disconnect notice. |
| `task.control` | Hub → Worker | One live control request (`taskId`, `requestId`, `operation: append` with required `message`, optional `delivery` and optional `afterRound`, or `operation: close` with neither) for the Worker's claimed Task. See [Live Harness Control](#live-harness-control). |
| `task.control_result` | Worker → Hub | The correlated answer (`taskId`, `requestId`, `operation`, `outcome`, optional `delivery`, optional `reason`, optional `roundNumber`, `startsRound`). |

### Representative Frame Example

```json
{
  "kind": "hub.wakeup",
  "messageId": "msg_wakeup",
  "workerId": "ABCDEFGHJKMNPQRT",
  "sentAtMs": 1010,
  "payload": { "taskId": "ABCDEFGHJKMNPQRS" }
}
```

## Live Harness Control

CLI live Append and Close requests are authorized by the Hub using existing Task write authority or a `collaborate` Space grant on the Task's own Space; only the current claiming Worker receives them, and only for its matching claimed Task (`starting`, `running`, `idle`, or `closing`) and its current connection. `read` and `execute` grants alone do not authorize live control. One correlated request/reply envelope over the existing Worker connection serves `append` (`steer` or `followUp`) and `close`; there is no pause/resume or separate status-control operation. `steer` remains synchronous, best-effort, ephemeral live control and is never persisted or deferred: no active turn or a busy control path answers an explicit error immediately, and there is no automatic conversion to `followUp`. Durable Task-directed `followUp` inputs are persisted by the Hub in `task_inputs` before delivery and drained as one batched `task.control` Follow-up request using the batch ID as the request `requestId` (see [Task model — Task Inputs](task-model.md#task-inputs)); `close` remains a graceful live drain request with no persisted control record. Append is same-Task only: every claimed Harness-backed Task starts a fresh native Session, and no operation restores or reuses a Session across Tasks. There are no pending user-input relays, per-operation frames, offline `steer`/`close` queues, or persisted steer/close records (see [Interactive execution](harness-integration.md#interactive-execution)).

**Client surface.** `POST /v1/tasks/{id}/control` carries the tagged `TaskControlRequest` (`append` with message/delivery and optional `afterRound`, or `close` with neither) and answers `200` with `TaskControlReply { taskId, requestId, operation, outcome, delivery?, reason?, roundNumber?, startsRound, inputId?, inputStatus?, batchId?, targetRoundNumber? }`; durable `followUp` fields are optional and absent on steer/close replies; authentication, visibility and malformed input keep their ordinary HTTP errors. Shapes are owned by [Hub API — Live Task control](hub-api.md#live-task-control).

**Relay.** The Hub validates authority and shape, then forwards one `task.control` frame only on the claiming Worker's current connection and waits a bounded [control reply timeout](storage.md#fixed-constants) for the `task.control_result` whose envelope `replyTo` equals the request frame's `messageId` and whose `taskId`, `requestId` and `operation` match, from that same connection. The Hub relays at most one outstanding control request per Task and a fixed small number per Worker; another request while one is in flight for that Task or Worker limit is `rejected` (`controlBusy`). The pending entry lives only in Hub memory and is dropped when answered, timed out, or the connection changes; a frame whose pending entry is already gone is discarded before it is written to the socket, so a request the Client already saw as `uncertain` is never delivered late. A frame that cannot be queued answers `unavailable` (`workerOffline`), because nothing was sent.

| Outcome | Meaning |
| --- | --- |
| `accepted` | The serialized driver registered the input or latched graceful Close. For append this is acceptance only: it never proves that a new Round started. |
| `rejected` | Invalid for the current condition (`taskNotLive`, `roundMismatch`, `closing`, `controlBusy`, `requestIdReused`) or the native queue refused a follow-up (`nativeRejected`). |
| `unsupported` | The Executor or Harness does not offer the operation or the requested delivery (`notInteractive`, `notSupported`). |
| `unavailable` | No live native control channel is reachable (`workerOffline`, `noLiveExecution`, `controlChannelLost`); nothing was sent natively. |
| `uncertain` | The request may or may not have taken effect (`replyTimeout`, `connectionChanged`, `nativeDeliveryUnknown`, `requestInFlight`) or the Harness refused it after delivery (`nativeRejected`). It is never retried automatically. |

**Durable input batches.** For a drained `followUp` batch the Hub sends one `task.control` append frame with `delivery: followUp`, `requestId = batchId`, the combined message preserving each input's identity and source Task/source Round provenance, and the target Task's current Round as the `afterRound` compare-and-act guard. The batch is delivered only when the target Task has an eligible active execution (`running` or `idle`); `held`, `queued`, and `starting` inputs stay `pending` until the normal lifecycle makes delivery eligible. The Worker's bounded request-ID window deduplicates accepted `requestId`/`batchId` values: a retried batch with the same identity returns its recorded answer and is never applied twice. A Worker reply maps to the durable input states: `accepted` correlates the batch to the running or anticipated Round (`delivered`), `unsupported`/`rejected` are definitive (`failed`), an ambiguous `uncertain` outcome retains evidence and is never replayed automatically, and `unavailable`/temporary `controlBusy` leave rows `pending` for the next relevant wakeup. For an Idle start, the batch ID becomes the new Round's durable `Round.requestId`; an accepted Idle input never creates a Round by itself.

**Idle start correlation.** An accepted idle input records its `requestId`; a new Round's durable `Round.requestId` names the input that actually opened it, and a rejected input records the claim's `lastRejectedRequestId`. A client correlates an idle start through `Round.requestId`, never by inferring from a previous `idle` observation. `TaskControlReply.roundNumber` is the actual running Round when one is open, or the expected next Round for a `starting` Task; `startsRound` is `true` when the request must open that anticipated new round with an exact `requestId` match and `false` when the Round is already open. A waiter matches both the exact `requestId` and the round number; a rejected input matching `lastRejectedRequestId` resolves to rejection rather than a settlement. For `steer` (and the raw `task.control` guard), `afterRound` remains an optional compare-and-act guard enforced at the serialized driver: it must match the open Round during execution or the last settled Round during Idle, and any mismatch returns `rejected` (`roundMismatch`) before a native write. For durable `followUp` batches, `afterRound` is the Hub batch-selection gate (`after_round <= current_round`); the Hub sends the target Task's current Round as the batch guard and a mismatch leaves the rows available for the next wakeup.

**Correlation and staleness.** `requestId` is Client-chosen (`[A-Za-z0-9_-]`, 1–64) and keyed by Task. The Worker registers each request ID before any native write or Close latch and keeps a bounded window (the most recent 128) of request IDs with an operation fingerprint for the life of the native execution: repeating the same request with the same ID returns the recorded answer (or `uncertain` `requestInFlight` while the first is still being processed) and never applies twice; the same ID with a different payload is `rejected` (`requestIdReused`). A durable input batch uses its stable `batchId` as this `requestId`, so accepted batch/request identities are deduplicated on retry. A frame from a superseded connection is never processed, a request for a Task the Worker does not hold live is `unavailable`, and a reply is accepted only on the connection the request was sent on. There is no offline `steer`/`close` command queue and no hidden control replay; durable Task inputs live in `task_inputs`, not in the Worker.

**Worker handling.** The Worker answers each request from a per-Task task off the session loop, so a slow native acknowledgement never delays heartbeats, cancellation or other Tasks; it holds no lock that cancellation needs while waiting. Every native wait is bounded by the [native control bound](storage.md#fixed-constants); the runtime gives up on the Adapter 500 ms after that bound, still below the Hub's reply timeout.

**Ordering with handling end.** The Worker serializes Append acceptance, Close acceptance, Round settlement, lifecycle transitions, and final cleanup per execution as defined in [Interactive execution](harness-integration.md#interactive-execution). Begin, Idle and settlement are determined only inside that serialized driver. Before relaying an accepted Close, the Hub attempts to drain the Task's already-accepted pending durable inputs. Once Close is accepted the Task is `closing`, new `append` requests are `rejected` (`closing`) while existing cancellation remains available, and already-accepted work drains even if a pending prompt then opens a Round that stays `closing`; that Round settles with reason `closed` before Finish. Close answers stay independent of the settlement answers. Repeated Close during drain/closing is accepted without abandoning work or reopening; existing correlation rules replay recorded answers. Once handling ends, ordinary no-live/terminal rejection applies.

## Live control freshness

The Worker's heartbeat carries an optional `liveTaskIds` array: the Task IDs whose interactive execution still has a usable native control channel on the current connection. This is freshness data only; it never carries a business status and never drives a lifecycle transition. Sample the serialized driver's actual control availability, never infer from Progress, assistant text, Task status, or process existence. Omit Tasks whose control channel is gone.

An `idle` Task is **actionable** only when a full Task read confirms current-connection proof of live control: the Task's `idle` status is the last confirmed durable state, and its ID appears in the current connection's `liveTaskIds` from the Worker that holds its claim. The Hub keeps the bounded array in memory exactly as the current connection reported it, replaces that connection's previous sample (clearing omissions), and discards it on connection loss/replacement or lease expiry. Receiving a sample reads nothing from the Store. An array beyond the [live control bound](storage.md#fixed-constants) is a protocol error that closes the session. After reconnect a still-live driver supplies a fresh sample; a restarted Worker with lost stdin reports no live control. Unknown never proves termination.

Full Task reads expose `workerOnline` and `controlAvailable` as separate connectivity and freshness facts, plus `claimReleasedAtMs`; they expose no per-Task body of the observation in limited related summaries. Heartbeat freshness never invalidates SSE and has no lifecycle or scheduling effect; the next existing Task detail read obtains the latest sample available at the Hub. A client needing current live detail may use a bounded local refresh of that same read while detail is open. A client waiting for actionable idle or a settled Round rereads authoritative Task and Round facts; no heartbeat sample or stale previous idle satisfies that wait. No new status endpoint, durable state, control history or per-turn event. No Agent state frame. See [Hub API](hub-api.md).

## Task Handoff and Idempotency

```text
Hub commits the claim ─> replies ClaimTaskResponse
  └─> Worker: register taskId durably ─> Adapter.submit()
                 ├─ Serialized driver observes genuine begin ─> lifecycle Starting/Begin (Round opens)
                 ├─ Local round progress request or fallback poll ─> reconcile ─> HTTP POST /progress
                 ├─ Poll local Markdown Task Result ─> HTTP POST /result (Option Some = set, None = clear)
                 ├─ Tail Harness stdout ─> HTTP POST /activity (run + Activity items, optional round/parent)
                 ├─ Explicit Deliverable CLI ─> local socket ─> HTTP Artifact/Link reporting
                 ├─ Serialized driver observes Idle ─> lifecycle Settle (Round closes, Task ─> idle) or auto-close
                 └─ Observe end of Harness process group ─> lifecycle Finish (Task ─> finished)
```

- **No offer to release**: because the Worker claims after it has already chosen a Slot, there is no pre-send rollback. A claim either commits or loses the race.
- **Worker never reruns Hub policy**: the Worker checks only its authenticated connection, Task readiness, and presence of the requested Adapter—never capacity or Hub capability matching.
- **No duplicate execution**: Worker durably writes the Task record **before** invoking `Adapter.submit()`. A replayed claim reply for an existing Task is ignored.
- **Post-registration start failure converges as Finish**: If the local `Adapter.submit()` fails after durable registration (for example the Harness binary is missing or cannot start), the Worker keeps the claim, records the start failure as a local diagnostic on the per-Task record, reports the definite no-launch as a `Rejected`/`Finish` lifecycle sequence, and never re-submits. No Harness received the startup prompt, so neither an Activity timeline nor a raw archive is uploaded for that Task, no Round opens, and the Slot is released only once the claim is released by the confirmed Finish.
- **No `offer_acceptance_overdue` timer fencing**: Progress is an observation. Hub must never fence a Task merely because no Progress arrived within a timeout, even though the shipped Hub Prompt asks the Harness to report it.

## Task Lifecycle Reporting

The Worker reports serialized Round and Task transitions over Hub HTTP. A manual no-start rejection returns to `idle` when control remains usable. An automatic no-start rejection enters `closing`. A definite launch failure can go straight from `starting` to `finished` with zero Rounds. For every report, the Hub validates legal transitions, ownership, ordering and current-connection fencing. Heartbeat is liveness/freshness only and never produces a business transition.

- **Route and ordering.** `POST /v1/worker/tasks/{id}/lifecycle` accepts one `LifecycleReport { seq, observedAtMs, event }`. `seq` starts at `1` per claim and increases by exactly one for each accepted report. The Hub stores the latest accepted sequence and canonical report digest on the claim. The Worker retries the exact head of its durable queue until acknowledged.
- **Events.** `LifecycleEvent` is internally tagged `kind` with `camelCase` variants: `begin { roundNumber, requestId? }`, `rejected { requestId? }` (no-start), `closing`, `settle { roundNumber, reason }`, and `finish`. `reason` is `idle`, `closed`, `terminated`, `cancelled`, or `timeout`. Accepted Append is a control outcome and does not change Task status. A later Manual Round begins directly from `idle`.
- **Determination.** Genuine begin, Idle and settlement are determined only inside the Worker's serialized driver from native execution evidence. `begin` opens the next Task-local Round. The first Round begins from `starting`; a later Manual Round begins from `idle` and moves directly to `running`. An explicit `settle` precedes `finish` for any open Round. Settlement carries no Activity, Usage, or Progress. A durable `settle` with reason `idle` is the only evidence that satisfies an `idle` dependency; `TaskStatus::Idle` alone never does. Settlement and Finish recompute dependent readiness, promote eligible `held` dependents to `queued`, and request normal Worker wakeup.
- **Revocation independence.** Space-grant revocation never strands an already-claimed Task: ordered lifecycle reports, Progress, Result, Activity, and Deliverable writes remain accepted for the claim, and the Worker can still read its own claimed Task.
- **No mandatory telemetry.** Settle carries no output, Usage, or Progress. Round Result text and Usage are an independent Round-owned report; either field may be absent. A missing observation never blocks begin, settle, or finish.
- **Lifecycle evidence is independent of Activity.** The serialized driver captures native begin, Idle, settlement and conclusive termination. Activity parsing, sequence assignment, checkpoints, and uploads are observational telemetry: a parse failure, an unavailable Activity read, a rejected upload, or a missing checkpoint can never prevent a proven `settle` or `finish` from being reported, acknowledged, or replayed. Lifecycle correctness never waits for an Activity representation. The driver records each observed Round's exact boundary byte offsets with its durable lifecycle Round observation so restart recovery reconstructs provenance from that lifecycle source, never from an Activity upload. The only permitted dependency is one-way immutable provenance from the execution boundary to Activity, as specified in [Activity Round provenance](harness-integration.md#activity-round-provenance).
- **Round Result and Usage are not lifecycle.** They are reported independently, stored on the Round, and may be absent. Activity upload, parsing, and checkpoints never gate settlement or Finish.
- **No transition after Finish.** After handling has been concluded, late telemetry may extend the recorded Activity range, but no Round transition may be appended after `Finish`. Finalization waits (bounded) for the active driver's last checkpoint, and recovery converges through the same idempotent path with no driver.
- **ACK and idempotency.** The Hub answers each accepted or duplicate report with `LifecycleReceipt { taskId, seq, duplicate }`. An exact retry of the current `seq` with the same digest returns a duplicate receipt and is not applied twice. A lower `seq`, a gap, or a conflicting payload for the same `seq` is rejected and never applied. Late Activity retains its original attribution and cannot change a settled output or reopen a Round.
- **Durability.** The Worker persists pending lifecycle reports locally with their stable `seq` before submission and replays them in order after reconnect or Worker restart. There is no separate finish endpoint and no hidden control replay.
- **Settlement transaction.** The Hub persists a Round's settlement and the corresponding lifecycle transition in one transaction, together with any dependent promotion caused by a durable `idle` settlement. Round Result and Usage are independent optional reports; their absence never prevents actionable idle or settlement.

## Report selection

At startup and after a durable update the Worker indexes Tasks with work outstanding in memory. Active execution, unresolved identity, unacknowledged lifecycle reports (including Finish), cancellation, an open Round's Progress, Task Result, Round Result or Usage, or Deliverable keeps work eligible. A pending Round Result or Usage keeps the Task eligible after Finish so its independent upload can still be retried; neither blocks Finish. Unconfirmed archives use a separate in-memory index and one sequential transfer loop. Persist the local Finish acknowledgment only after both final file observation attempts. If the final Result intent cannot be durably saved, Finish remains pending for a later pass; it never waits on a Hub Result upload. A torn or unsafe final Progress or Result read is retried within the fixed [final observation cutoff](storage.md#fixed-constants): a later complete snapshot is synced, and reaching the cutoff preserves the last Hub value rather than inventing absence. A restart before that point repeats the idempotent lifecycle Finish and resumes pending ordered reports. Once settled, later file edits need an explicit local command. Retention still uses the slower maintenance sweep and the Hub archive stamp. New persisted intents return to the work set automatically.

On reconnect only an ambiguous claim blocks new admission. The HTTP reporting loop runs independently with at most four concurrent Task reconciliations. Ordered lifecycle reports replay from the last acknowledged `seq`; they are never inferred from reconnect or staleness. A cancellation answer has one WSS acknowledgment path. Pending answers retry round-robin, one every two seconds, even without reconnecting. The original cancel answer is immutable. Only observed group disappearance proves termination.

## Restart Recovery

A Worker that restarts after a crash (or a normal restart) runs recovery **before** accepting new claims:

- **Local index**: The Worker loads its non-terminal per-Task records once at startup and writes through on every change. Slot selection, report flushes, and cancels never rescan disk.
- **Process identity**: `executionRef` in `task.json` encodes the boot ID, the process-group ID, and the group leader's start time. Recovery compares these against the live system. See [Storage — Worker per-Task directory](storage.md#worker-per-task-directory-and-taskjson).
- **Recovery on start**:
  - process group gone: handling ended; replay any unreported ordered lifecycle sequence ending in Finish, and keep any cancel answer already recorded unchanged;
  - leader alive with a matching start time: re-adopt process identity for observation and cancellation. The native control channel is the Worker-held stdin pipe and is never recoverable after a Worker restart, so live control answers `unavailable` (`controlChannelLost`) and the Task is never reported `idle` or live. A restart with lost native stdin cannot manufacture resumed live control or a resumed Round; an open Round is settled with reason `terminated`, every re-adopted interactive Harness execution is safely ended at once through the existing proven-group termination, then converges Finish. Messages the previous Worker process held are lost and are not resubmitted. Cancel signals the group, and the Worker polls for the group to disappear before reporting Finish;
  - anything else: `uncertain`, and the group is never signalled.
- **Pending cancels**: `worker.hello` lists the Worker's retained Task IDs, so the Hub replays unacknowledged `task.cancel` while handling `hello`. A live `task.cancel` that cannot be queued because the connection's bounded outbound queue is full causes the Hub to drop that exact current connection; the Worker reconnects and the same `hello` replay delivers the durable cancellation instead of the frame being silently lost. The replay is bounded (10 s) and stops immediately when a newer connection supersedes it; a Store read or socket failure closes the session instead of admitting it, so the next `hello` retries the durable replay. No cancellation queue or retry scheduler exists.
- **Flush**: The Worker flushes unacknowledged HTTP ordered lifecycle reports, Progress, Task Result and Deliverable writes, then WSS cancel reports. Ordered lifecycle reports replay from the last acknowledged `seq`; the Worker never blindly resubmits.
- **Slot release**: A Slot is free only once its Task's `Finish` lifecycle report is acknowledged, or once the Worker has itself observed the original process group gone (`confirmed`). A Task-local cancellation leaves the Task terminal immediately but retains the claim until that confirmed Finish; only a proven-gone execution or definite no-launch releases the Slot. An acknowledged `failed` or `uncertain` cancel never frees it; the Worker keeps probing and frees the Slot as soon as the group is observed gone, including after an operator kills it by hand. A Slot whose execution can never be shown to have ended stays occupied.

## Worker Local State, Control Socket, and Shutdown

- Worker uses **one lightweight local store** under `worker/tasks/<taskId>/task.json` for task
  correlation, the claimed `TaskDefinition` and first-claim Context snapshot, pending ordered
  lifecycle reports and their `seq`, pending Progress/Result/Deliverable intent, and the outstanding
  hashes and offsets. Round-scoped `rounds/<number>/progress.json` and one task-wide `result.md`
  live beside it. There is no separate state, results, or inventory directory. The exact fields,
  layout, and retention gate are owned by [Storage — Worker per-Task directory](storage.md#worker-per-task-directory-and-taskjson).
- **Local control socket** (`worker/control.sock`, mode `0600`): execution-local CLI commands write one JSON request line here and read one `LocalReply`. Every operation names its actual Task ID; the Worker resolves its own recorded Task and rejects an ID it never registered. `myrlet context <task-id>` returns the complete Hub, Space, Worker, and Task Context from the first-claim snapshot and the claimed definition; it never rereads mutable Hub state, never paginates, and rejects a reply over the fixed [local reply bound](storage.md#fixed-constants). The snapshot survives Worker restart and remains readable while the Hub is unreachable. Deliverable CLI operations use this same socket and LocalReply boundary; their command surface is owned by [Deliverables](deliverables.md). A late or duplicate command for an old Task therefore cannot affect a newer Task on the same Slot. The reply format and budget rules are owned by [Scoped Prompts and Context](context.md#context).
- On `SIGTERM` / `SIGINT`, Worker closes WSS, stops admitting claims, drains active work up to `shutdownTimeoutMs` in `worker.yaml` (default 30 s per [Overridable defaults](storage.md#overridable-defaults)), reaps owned Unix process groups where applicable, and exits without fabricating `finished` reports.
- If a critical runtime loop (session, local control socket, exit handling, reporting, Slot probe, maintenance, or archive transfer) stops, the Worker takes the same bounded drain and exits non-zero for its supervisor to restart. A metrics sampler failure only stops metrics.

### Drain mode

`SIGUSR1` puts a running Worker into **drain** without exiting it. In drain the Worker:

- ignores every incoming `hub.wakeup` and admits no new claim, so it takes no new work;
- keeps its WSS session, heartbeats, and cancellation handling, so it stays online and reachable for its already-claimed Tasks;
- lets every currently running Slot finish its execution and converge its ordered lifecycle reports, Round-scoped Progress, Task Result, Deliverable, and Activity reports normally.

Drain is in-memory and process-lifetime only: it is never persisted, never reported in `worker.hello`, and a restart clears it. It is a lighter operator step than shutdown for retiring a Worker from rotation while its in-flight work completes. An operator who wants the Worker to stop entirely still sends `SIGTERM` / `SIGINT`.

### Progress sync

`myrlet progress <task-id>` sends one JSON line, for example `{"operation":"progress","taskId":"ABCDEFGHJKMNPQRS"}`, through the local control socket. The CLI supplies neither a file path nor a report body. The Worker resolves the Task's current Round safely from its local state, reads that Round's `progress.json`, applies the [Progress validation and normalization rules](harness-integration.md#progress-steps), compares the normalized value, and sends a changed snapshot with its `roundNumber` through the existing [Worker HTTP endpoint](hub-api.md#worker-lifecycle-progress-result-activity-deliverable-and-archive-reporting-http). A delayed or stale write for an older Round is never attributed to the current Round. The command, fallback poll, reconnect flush, and restart recovery all enter the same serialized per-Task reconciliation. A low-frequency fallback poll covers missed commands and unavailable sockets.

The existing `LocalReply` separates three observations. `localReceipt` records local handling of the request; `outcome` states whether the file was missing or invalid, unchanged and confirmed, or valid with delivery pending or confirmed. `hubConfirmed` is true only for the current normalized value with a known Hub acknowledgement (including an unchanged, previously confirmed value). A valid report awaiting delivery is pending and unconfirmed. On invalid input the outcome identifies the validation failure and the Worker makes no Hub write. If the socket is unavailable there is no local receipt; the Harness can retry the command after the write. Sync never requests Finish.

Repeated notifications for the same snapshot coalesce. Persist pending sync intent and the observation stamp and hash for an outstanding write in the existing per-Task record before sending. Advance the confirmed hash only after acknowledgement. On transport failure, reconnect or Worker restart, reread the local file. Replay the same pending snapshot with the same stamp to recover a lost acknowledgement; send a newer valid value with a newer stamp, even if it matches an older confirmed hash. Defer on missing or invalid input, preserving pending intent and the last accepted Hub value. A pending intent that could not be delivered before its Round settled is retired when Settle is acknowledged, because the Hub accepts Progress only while the Round is open; the last accepted Hub value is preserved and no additional queue is used. A valid explicit empty plan follows the same write and retry rules as any other snapshot.

### Deliverable local operations

The execution-local Artifact and Link commands (`attach`, `detach`, `link`, `unlink`) are defined by [Deliverables](deliverables.md). They use the existing control socket and LocalReply boundary, name the registered Task ID, and never expose Hub credentials to the Harness.

The CLI resolves an Artifact path relative to the Harness's current working directory. The Worker validates that the source is a readable regular file and not a symlink, then serializes admission with other operations for this Task, stages a private copy and persists the pending Deliverable intent before returning a local receipt. Artifact and Link registration capture immutable optional provenance at local command acceptance, as defined in [Deliverables](deliverables.md#round-provenance). Whole-object upload, integrity verification, and Link retry semantics are owned by [Hub API](hub-api.md) and [Deliverables](deliverables.md). Storage owns the exact staging path and cleanup gate; a Task directory remains until no Deliverable operation or staged Artifact is outstanding.
