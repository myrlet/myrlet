# Myrlet Architecture

This directory is the **single normative contract** for Myrlet's first release (`0.1.0`).

Myrlet is a self-hosted, single-Hub, cross-host Task Broker connecting Humans, Owner Agents, and enrolled Workers across machines. The [Product brief](../../PRODUCT.md) explains why these independent execution environments are connected.

> **Core boundary:** Hub owns Task and Worker facts. Owner Agents make decisions. Workers execute independently.
> Hub persists information, enforces authorization, and applies the explicit Task coordination and selection rules defined by this contract. It does not interpret capabilities, choose models on semantic grounds, decide task decomposition, assess Deliverables, or determine the next business action.
> Harnesses own execution semantics and their own installation, config, credentials, Sessions, and Harness-managed Workspaces. A Myrlet [Space](spaces.md) is only a logical Task grouping with at most one optional shared [Prompt](context.md#scoped-prompts); it is not a Harness Workspace or a filesystem workspace.
> Workers start Harnesses through thin adapters in a private per-Task directory, watch the Progress and Result files, parse the Harness's own structured stdout into an activity timeline, Summary, and run record, and manage the Task's one [Deliverable](deliverables.md), including explicitly registered Artifacts and Links.
> Harnesses use the documented `myrlet` CLI for any Myrlet operations; they never connect to Worker WSS or Hub internals.
> Myrlet is not a Planner, Workflow/DAG Engine, Agent Harness, Result Verifier, Approval Engine, Sandbox, or LLM Gateway.

An Owner may be interactive or run in the background using the same authorized operations. Neither pattern adds a principal type or a Hub-side Agent loop. The [CLI watch contract](../../skills/myrlet/references/cli.md#watch) provides an observation interface; authoritative reads, not notification delivery, establish current Task facts. Owner Agents choose what Context to pass between Tasks within their authority. The Hub does not infer that relationship or dependency implies full read access (see [Task read visibility](authorization.md#task-read-visibility)).

Integration is deliberately thin: native Harness functionality stays native, and missing execution observations are not synthesized for feature parity. The Hub enforces its own information and operation permissions; isolation and external access remain the operator's responsibility under the [non-invasive Harness boundary](authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox). This does not relax the current deployment or claim requirements.

## Authority Order

1. This directory (`docs/architecture/`).
2. Wire DTOs implementing this contract (all HTTP & WSS JSON uses `camelCase`).
3. Source code and tests.
4. Historical Issues, PRs, and Git history (context only).

Pre-release formats carry **no backward-compatibility obligation**. Change canonical formats in place and delete obsolete paths rather than adding shims, dual-read paths, or migrations.

The canonical `taskId` and `workerId` format is a single opaque 16-character Crockford Base32 value. A development Hub database or Worker credential created under an earlier identity format must be discarded and recreated; there is no legacy format, parser, credential migration, or mixed-version support.

## Concept Ownership Index

Each concept has exactly one owning section. Change the rule there and link to it everywhere else.
The documents in this directory are listed under their owning concept; there is no separate
document catalog.

| Concept | Owning section |
| --- | --- |
| Core boundary, authority order, identities, invariants, non-goals, glossary | this file |
| Task fields, Task Tree, dependencies, submission and readiness, pending edits | [Task model](task-model.md) |
| Draft capture, manual trigger, repeat successor field-copy rules | [Task model — Draft Capture, Trigger, and Repeat](task-model.md#draft-capture-trigger-and-repeat) |
| One Deliverable per Task, its four parts, independent updates, Harness-facing command surface | [Deliverables](deliverables.md) |
| Task lifecycle and legal transitions | [Task model — Lifecycle](task-model.md#lifecycle) |
| Task Bundle import, copy/retry, coordination-only parents | [Task model](task-model.md) |
| Space model, Task `spaceId`, catalog CRUD, delete protection | [Spaces](spaces.md) |
| Scoped Hub/Space/Worker Prompts, Prompt storage and management, claim snapshot and budget, the `myrlet context` reply and its bounds | [Scoped Prompts and Context](context.md) |
| Startup prompt composition and prompt visibility | [Harness integration — Startup prompt](harness-integration.md#startup-prompt) |
| Principals, permission tiers, authentication rules | [Authorization — Principals and permission tiers](authorization.md#principals-and-permission-tiers) |
| Task ownership, per-Task authority, takeover | [Authorization — Task ownership](authorization.md#task-ownership) |
| Task read visibility and one-hop related summaries | [Authorization — Task read visibility](authorization.md#task-read-visibility) |
| Worker and Agent observability | [Authorization — Worker and Agent observability](authorization.md#worker-and-agent-observability) |
| Admin Local Root, Admin CLI credentials, Device Authorization, the shared Web login credential (token or chosen passphrase), browser sessions, and remote credential revocation | [Authorization — Admin credential lifecycle](authorization.md#admin-credential-lifecycle) |
| Worker pairing codes, credentials, rotation, revocation | [Authorization — Pairing and Worker credentials](authorization.md#pairing-and-worker-credentials) |
| Worker approval, inventory reporting, re-pairing | [Authorization — Worker trust and approval](authorization.md#worker-trust-and-approval) |
| Capability list (Admin-managed `capabilities` names) | [Authorization — Capability list](authorization.md#capability-list) |
| WSS TLS verification, filesystem and path safety, untrusted input | [Authorization — Transport and Filesystem Safety](authorization.md#transport-and-filesystem-safety) |
| Explicit no-sandbox Harness boundary and secrets handling | [Authorization — Non-Invasive Harness Boundary](authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox) |
| Worker topology, enrollment flow, WSS transport and frames | [Worker protocol](worker-protocol.md) |
| Worker resource metric sampling, boundary/units, best-effort delivery, latest-by-sequence projection | [Worker protocol — Worker resource metrics](worker-protocol.md#worker-resource-metrics) |
| Worker metric HTTP report/history routes, DTOs, pagination, freshness projection | [Hub API — Worker resource metric reporting](hub-api.md#worker-resource-metric-reporting) |
| Current connection | [Worker protocol — Current connection](worker-protocol.md#current-connection) |
| Live Harness control (Append and Close) | [Worker protocol — Live Harness Control](worker-protocol.md#live-harness-control) |
| Wakeup and claim, handoff and idempotency | [Worker protocol — Wakeup and claim](worker-protocol.md#wakeup-and-claim) |
| Restart recovery | [Worker protocol — Restart recovery](worker-protocol.md#restart-recovery) |
| Startup configuration | [Worker protocol — Startup configuration](worker-protocol.md#startup-configuration) |
| Local control socket and Worker shutdown | [Worker protocol — Worker local state, control socket, and shutdown](worker-protocol.md#worker-local-state-control-socket-and-shutdown) |
| Adapter contract, executors, launch mode, interactive control, settlement and manual completion, startup prompt | [Harness integration](harness-integration.md) |
| Progress file, Result file, `done`, end detection | [Harness integration — Progress and Result files](harness-integration.md#progress-and-result-files) |
| Activity capture (timeline, upload) and the raw Task archive | [Harness integration — Activity capture](harness-integration.md#activity-capture) |
| Run record and the final native execution outcome | [Harness integration — Run record and execution outcome](harness-integration.md#run-record-and-execution-outcome) |
| Summary source mapping and passive capture | [Harness integration — Activity capture](harness-integration.md#activity-capture) |
| Deliverable Task-detail projection and HTTP Artifact/Link routes, request/response DTOs, stable errors, invalidation event | [Hub API](hub-api.md) |
| Artifact and Link read/write authorization | [Authorization — Task ownership](authorization.md#task-ownership) and [Authorization — Task read visibility](authorization.md#task-read-visibility) |
| Hub Artifact filesystem layout, SQLite metadata, size bounds and retention | [Storage, configuration, and runtime state](storage.md) |
| Worker-local Artifact staging, local control-socket operations and retry after restart | [Worker protocol — Deliverable local operations](worker-protocol.md#deliverable-local-operations) |
| Result, Progress, and activity convergence | [Harness integration — Convergence](harness-integration.md#result-progress-and-activity-convergence) |
| HTTP conventions, error body, route tables, DTO shapes | [Hub API](hub-api.md) |
| SSE mechanics and event kinds | [Hub API — Live invalidation](hub-api.md#live-invalidation) |
| Global Snapshot shape | [Hub API — Global Snapshot](hub-api.md#global-snapshot) |
| Ingress bounds and shutdown behavior | [Hub API — Ingress bounds and shutdown](hub-api.md#ingress-bounds-and-shutdown) |
| `MYRLET_HOME` layout, locks, SQLite tables, Artifact filesystem layout, per-Task directory, `hub.yaml`, `worker.yaml`, environment variables, fixed constants, overridable defaults | [Storage, configuration, and runtime state](storage.md) |
| Worker metric history table, raw retention, cadence and freshness bounds | [Storage, configuration, and runtime state](storage.md) |
| Crates, binaries, client surfaces | [Platform](platform.md) |

## Distinct Identity Boundaries

Never collapse these identities into one another or let one grant the authority of another:

`taskId` and `workerId` share one opaque canonical format: exactly 16 uppercase Crockford Base32 characters (80 cryptographically random bits), with no prefix, separator, timestamp, or embedded metadata. The Hub generates both; consumers must treat them as opaque, must not parse them, and must reject a noncanonical value at every input boundary.

| Identity | Meaning |
| --- | --- |
| `taskId` | Durable logical unit of work owned by Hub; the single identity of a handoff. |
| `workerId` | One enrolled machine (16 Crockford Base32 characters, 80 random bits, never hardware-fingerprinted). |
| `slotId` | One of a Worker's derived `slot-1`…`slot-N` execution/concurrency units (not a separate Worker identity or OS sandbox). |
| `executorKind` | The configured Harness adapter kind (`claude`, `codex`, `pi`, or `process`) selected for a Task. |
| `executionRef` | Worker-local handle to one submitted Harness process. It encodes the boot ID, the process-group ID, and the group leader's start time, so a restarted Worker can prove or disprove process identity. |

### Authorization Identities

Myrlet has two principal kinds — a Worker principal with a server-controlled `worker` or `owner` tier, and a separate Admin principal — plus Hub Local Root as an operating-system capability. Their tier table, authentication rules, and per-tier authority are owned by [Authorization — Principals and permission tiers](authorization.md#principals-and-permission-tiers). Harness Session, Thread, and Workspace identifiers are **Harness-private** and are not Myrlet identities.

## Glossary

- **Task** — the durable unit of work owned by the Hub and the single identity of a Hub-to-Worker handoff.
- **Draft** — a Task in the `draft` status. It captures a reusable definition without authorizing execution and is released only by an explicit manual trigger, which may atomically create one successor draft when `repeat` is set.
- **Worker** — one enrolled machine with a stable `workerId`; every Agent and Harness inside it shares that Worker's identity and tier. Its optional display `name` and its `roles` are Hub-stored attributes set by Admin (display and soft `preferredRole` matching only), never part of `worker.yaml`.
- **Slot** — one of a Worker's `slot-1`…`slot-N` execution/concurrency units, where N is the Worker's `slots` count; not a separate Worker or OS sandbox.
- **Executor** — one of the Worker's ordered, configured Harness adapters, identified by kind (`claude`, `codex`, `pi`, `process`); the first configured kind is the default.
- **Harness** — the external execution runtime (Claude Code, Codex, or Pi) that owns its own installation, config, credentials, Sessions, and Workspaces. The plain Process executor is not a supported production Harness: it captures no Activity and has no session.
- **Space** — a persistent logical grouping of Tasks with a stable `spaceId` and display name, optionally carrying one Markdown Prompt; never a filesystem workspace, Harness Session, sandbox, or Worker binding. Owned by [Spaces](spaces.md).
- **Prompt** — at most one optional Markdown instruction per scope, either the Hub (`hub`), one Space (`space:<id>`), or one Worker (`worker:<id>`). The first committed claim snapshots all three for one Task; owned by [Scoped Prompts and Context](context.md).
- **Owner** — the stored owner recorded on a Task as `ownerWorkerId`; it confers authority only while it is an unrevoked, owner-tier effective owner, and authority inherits from an effectively owned Task down to its subtree. `ownerWorkerId` is a Hub-generated field.
- **Claim** — the committed assignment of one `queued` Task to one Worker and Slot, recorded on the Task when it moves to `dispatched`.
- **Capability** — an Admin-listed name for an environment constraint a Harness cannot remove by itself (container/VM support, hardware, network reachability, host access, or a platform such as `xcode`); a Task may require one and a Worker may report it. Owned by [Authorization — Capability list](authorization.md#capability-list).
- **Progress** — the latest Harness-authored [step snapshot](harness-integration.md#progress-steps); the shipped Hub Prompt asks for it, while absence remains only an observation.
- **Deliverable** — the one Task-owned container for the last Assistant Summary, latest Markdown Result, explicitly registered Hub-managed Artifacts, and external Links. Its contract is owned by [Deliverables](deliverables.md).
- **Summary** — the last Assistant text captured passively from native Harness output and stored as one part of the Deliverable; it is not a generated report or verdict.
- **Result** — the optional latest-value Markdown report written by the Harness and reconciled to the Hub by the claiming Worker; it is one part of the Deliverable.
- **Artifact** — a file explicitly registered by the Harness and stored by the Hub under the Task's Artifact directory.
- **Link** — an external HTTP(S) URL and optional title stored as Deliverable metadata.
- **Activity** — the best-effort [Worker projection of Harness stdout](harness-integration.md#activity-capture) into a per-Task timeline keyed by `seq`; items may arrive late, out of order, or not at all. The raw archive independently preserves the complete stdout.
- **Task archive** — the exact, losslessly compressed Harness stdout bytes for one Task, verified by uncompressed length and SHA-256 within fixed compressed and uncompressed bounds and downloadable by any reader with full Task visibility; the Hub never deletes it through Task retention.
- **Run record** — one per Task: `executorKind`, the `model` the Harness emitted (`null` when absent), an observational native `sessionId`, the logical handling `startedAtMs` / `endedAtMs` on the Worker clock, the final native turn's optional `endOutcome` (`completed`, `failed`, or `interrupted`; absent = unknown), and normalized token `usage`.
- **executionRef** — a Worker-local handle to one submitted Harness process, encoding the boot ID, process-group ID, and group-leader start time.

## Core Invariants

1. **Single authoritative Hub**: One Hub process with one local SQLite database coordinates its enrolled Workers. Multi-Hub coordination and shared-DB multi-Hub operation are unsupported.
2. **Execution submission authorizes execution**: There is no separate user-facing dispatch command. `submit` (and atomic `import`) moves a Task to `queued` when every declared prerequisite is already `finished`, and leaves it `held` otherwise. A `draft` is never authorized by submission: only an explicit authorized manual `trigger` releases its existing Task ID to `held` or `queued` under the same readiness rule.
3. **Six Execution Task states, no verdict**: `draft`, `held`, `queued`, `dispatched`, `finished`, `cancelled`. Coordination groups only have a [derived display](task-model.md#coordination-only-parents). There is no `running`, `completed`, `failed`, or `uncertain` Task state. Hub never judges execution success or failure. A `draft` is not claimable and is never released implicitly by a Worker, elapsed time, or a satisfied dependency.
4. **Progress describes execution**: The Harness may publish its steps. The Worker relays the latest snapshot to the Hub. Step statuses are observations. Task lifecycle and scheduling follow the [Task model](task-model.md).
5. **Finish means handling ended**: Worker reports `finished` over Hub HTTP when its local handling ends (even if no Progress was written). `cancelled` is never overwritten by a later finish report.
6. **One Deliverable per Task**: The Task detail projection contains one Deliverable with Summary, Result, Artifacts, and Links. Summary is the last Assistant text passively captured from native Harness output; Result is the latest bounded `result.md` Markdown value; Artifacts are explicitly registered files stored by Hub; Links are external URL references. The four parts update independently and never change Task status. The claiming Worker owns reporting and reconciliation. Result keeps its latest-value hash/stamp semantics and no history; confirmed Artifacts persist with the Task, independent of raw archive and Worker-directory retention.
7. **Non-invasive Harness integration**: Myrlet never modifies, forks, injects hooks/plugins/MCP servers into, or sandboxes a Harness, and never makes an extra LLM call to produce Progress, Summary, Result, or Activity. It reads the Harness's own structured stdout for Activity and passive Summary capture. Harnesses explicitly register Artifact files and Links through the local CLI; the Worker mediates all Hub communication. Because Myrlet launches Harnesses in one unrestricted mode, a Worker MUST run in an isolated VM or container.
8. **Capacity is the Slot count**: A Worker's concurrency is exactly its configured `slots` count, and one Slot runs one Task; there is no separate advisory capacity. Nothing reserves a Slot before a claim. The Hub only checks that a claim's `slotId` is within `slot-1`…`slot-N`; which Slots are busy is the Worker's local state.
9. **Idempotent handoff, no silent retries**: Worker durably registers `taskId` before invoking an adapter; replay never double-submits. A Task is claimed at most once; a business retry creates a new Task linked by `sourceTaskId`, and submitting it applies the ordinary readiness rules (`held` or `queued`). A repeat draft's manual trigger creates at most one successor draft in the same transaction.
10. **Uncertainty stays visible**: Disconnects, timeouts, and missing reports never prove process termination and never synthesize terminal outcomes.
11. **Model-free control plane**: Hub, Worker, CLI, and core App require no LLM.
12. **Three-tier authorization, ownership, and current-connection control**: Hub authenticates the Admin principal or a Worker principal whose server-controlled tier is `worker` or `owner`. Worker reads are limited to Tasks claimed by that Worker and one-hop related-task summaries. Owner has global Task reads and Worker/Agent observability; Task writes require authority on the Task, held by the Task's effective owner or an effective owner of one of its ancestors. Admin owns Worker and system administration. Remote Admin access uses independently revocable per-device CLI credentials or one shared Web login credential (random token or chosen passphrase) that issues separate browser sessions; Hub Local Root is available only through the trusted local operating-system administrator identity and is never accepted over HTTP. All authorization is enforced server-side. Worker-originated claims and execution reports remain bound to the actual Worker credential; Admin cannot impersonate a Worker. Control-plane mutations retain constant-time SHA-256 bearer verification, `Idempotency-Key`, one in-memory current WSS connection per Worker with its `connectionId` token required on every Worker HTTP write, monotonic `observedAtMs` stamps on Progress and Result, `seq`-keyed Activity upserts, single-writer precondition checks, and the unique claim. Deliverable reads follow full Task visibility; Artifact and Link writes are accepted only from the claiming Worker.
13. **One process per data root**: Hub and Worker each hold an exclusive, non-blocking OS file lock (`hub/hub.lock`, `worker/worker.lock`) for the process lifetime. A second process on the same `MYRLET_HOME` fails to start instead of sharing or corrupting state.
14. **Code is a liability**: Keep the smallest responsibility, schema, and state space that satisfies these invariants.

## Explicit Non-Goals (Cut from Baseline)

To prevent over-engineering in `0.1.0`, the following are explicitly **excluded** from this contract:

- Arbitrary configurable RBAC, custom permission scopes, multi-tenant isolation, explicit Task Assignment records / grant tokens, and per-Agent credentials. Myrlet uses only fixed `worker` / `owner` / `admin` tiers, Task ownership by an owner-tier Worker (authority inheriting down the tree), and one-hop related-Task visibility.
- Multi-stage credential issuance, per-Task or per-claim approval, approval workflows, Hub self-service configuration history or rollback, deterministic credential seed derivation, and proxy `X-Forwarded-For` rate limiters.
- Task `priority` scheduling or validation ceremony, Human Inbox, and Owner notification delivery.
- Automatic draft triggers, shell cron/timers, PR watchers, automatic Dev/QA loops, Hub-managed trigger conditions, Task templates or abstract Task entities, and a general scheduler. Draft release is manual-only.
- `GET /v1/work`, `GET /v1/history`, `POST /v1/matches/preview`, `POST /v1/task-bundles/preview`, Queue Intent stale reauthorization, and SHA-256 view-fingerprint / signed pagination cursors.
- A general `dispatch` operation, Hub-side offer/accept/release handoff states, refusal codes, candidate polling loops, hidden scheduling scores, automatic fallback, and capability relaxation.
- Result revision counters, Result history, multi-writer conflict resolution, content CAS, and separate "missing" vs "clear" business states.
- Deliverable status, approval, acceptance, verification, Artifact revision history, global content-addressed storage, cross-Task deduplication, external object storage, and automatic workspace/repository scanning.
- `worker.reconciliation_query` / `hub.reconciliation` paginated scans, cancel report-fingerprint refusal state machines, 60-second `offer_acceptance_overdue` heartbeat sweeps, and 3-table polling Outbox workers.
- Worker-managed Git worktree leases, toolchain/SDK probing or Harness installation/profile management in Worker Core, Harness-owned Session storage/Workspace management, cross-Task native Session discovery/read/resume or migration, native Session backup or file location, parked Slot waiting for an outstanding native user-input response (distinct from a settled manual execution waiting for a new turn), native user-input/approval request relays, Web UI Task or live-Harness control mutations, and Model Proxy routes.
- Task or relationship mutation through a Graph / Work Atlas canvas editor, Saved Views, static topology diagrams, and production-bundled demo fixtures or component galleries.
- Space-to-Worker binding, Worker affinity, per-Space Worker pools, and filesystem/worktree/sandbox management behind a Space.
