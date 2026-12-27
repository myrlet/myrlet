# Myrlet Architecture

This directory is the **single normative contract** for Myrlet's first release (`0.1.0`).

Myrlet is a self-hosted, single-Hub, cross-host Task Broker connecting Humans, Owner Agents, and enrolled Workers across machines. The [Product brief](../contributing/product.md) explains why these independent execution environments are connected.

> **Core boundary:** Hub owns Task and Worker facts. Owner Agents make decisions. Workers execute independently.
> Hub persists information, enforces authorization, and applies the explicit Task management and selection rules defined by this contract. It does not interpret capabilities, choose models on semantic grounds, decide task decomposition, assess Deliverables, or determine the next business action.
> Harnesses own execution semantics and their own installation, config, credentials, Sessions, and Harness-managed Workspaces. A Myrlet [Space](spaces.md) is only a logical Task grouping with at most one optional shared [Prompt](context.md#scoped-prompts); it is not a Harness Workspace or a filesystem workspace.
> Workers start Harnesses through thin adapters in a private per-Task directory, watch the round-scoped Progress and task-wide Result files, parse the Harness's own structured stdout into an activity timeline, per-Round output and a run record, and manage the Task's one [Deliverable](deliverables.md), including explicitly registered Artifacts and Links.
> Harnesses use the documented `myrlet` CLI for any Myrlet operations; they never connect to Worker WSS or Hub internals.
> Myrlet is not a Planner, Workflow/DAG Engine, Agent Harness, Result Verifier, Approval Engine, Sandbox, or LLM Gateway.

An Owner may be interactive or run in the background using the same authorized operations. Neither pattern adds a principal type or a Hub-side Agent loop. The [CLI watch contract](../../skills/myrlet/references/cli.md#watch) provides an observation interface; authoritative reads, not notification delivery, establish current Task facts. Owner Agents choose what Context to pass between Tasks within their authority. The Hub does not infer that relationship or dependency implies full read access (see [Task read visibility](authorization.md#task-read-visibility)).

Integration is deliberately thin: native Harness functionality stays native, and missing execution observations are not synthesized for feature parity. The Hub enforces its own information and operation permissions; isolation and external access remain the operator's responsibility under the [non-invasive Harness boundary](authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox). This does not relax the current deployment or claim requirements.

## Authority Order

1. This directory (`docs/architecture/`).
2. Wire DTOs implementing this contract (all HTTP & WSS JSON uses `camelCase`).
3. Source code and tests.
4. Historical Issues, PRs, and Git history (context only).

Pre-release formats carry **no backward-compatibility obligation**. Change canonical formats in place and delete obsolete paths rather than adding compatibility shims or dual-read paths; a storage-defined schema cutover may migrate an immediately preceding shape in place in one transaction and delete the superseded column or format.

The canonical `taskId` and `workerId` format is a single opaque 16-character Crockford Base32 value. A development Hub database or Worker credential created under an earlier identity format must be discarded and recreated; there is no legacy format, parser, credential migration, or mixed-version support.

## Concept Ownership Index

Each concept has exactly one owning section. Change the rule there and link to it everywhere else.
The documents in this directory are listed under their owning concept; there is no separate
document catalog.

| Concept | Owning section |
| --- | --- |
| Core boundary, authority order, identities, invariants, non-goals, glossary | this file |
| Task fields, Task Tree, structured `finished`/`idle` dependencies, submission and readiness, pending edits | [Task model](task-model.md) |
| Task claim priority (`high`/`normal`/`low`), claim ordering, Role default | [Task model — Task Priority](task-model.md#task-priority) |
| Draft capture and manual trigger, standalone Schedules with occurrence dedup and pause/resume | [Task model — Draft Capture and Manual Trigger](task-model.md#draft-capture-and-manual-trigger) |
| One Deliverable per Task, its parts, independent updates, Harness-facing command surface | [Deliverables](deliverables.md) |
| Shared operator Inbox and message access | [Hub API](hub-api.md#operator-inbox) and [Authorization](authorization.md#inbox-authority) |
| Task lifecycle, legal transitions, Rounds, Idle | [Task model — Lifecycle](task-model.md#lifecycle) and [Task model — Rounds](task-model.md#rounds) |
| Task Bundle import, copy/retry | [Task model](task-model.md) |
| Space model, per-Space Worker grants (`read`/`collaborate`), Task `spaceId`, catalog CRUD, delete protection | [Spaces](spaces.md) |
| Roles (static Task blueprints), readable Task handles | [Collaboration — Roles and Readable Handles](collaboration.md#roles-and-readable-handles) |
| Space Chat, unified `messages` table, `@mention` routing to Tasks and Inbox, low-noise `@owner` notification | [Collaboration — Space Chat and Unified `messages`](collaboration.md#space-chat-and-unified-messages) |
| Coordinator-only `Hub Memory`, `Space Memory`, and `Space Board` with optimistic locking and 5-revision history | [Collaboration — Coordinator-Only Memory and Space Board](collaboration.md#coordinator-only-memory-and-space-board) |
| Scoped Hub/Space/Worker Prompts, Prompt storage and management, claim snapshot and budget, the `myrlet context` reply and its bounds | [Scoped Prompts and Context](context.md) |
| Startup prompt composition and prompt visibility | [Harness integration — Startup prompt](harness-integration.md#startup-prompt) |
| Principals, permission tiers, authentication rules | [Authorization — Principals and permission tiers](authorization.md#principals-and-permission-tiers) |
| Task ownership metadata, immutable creator provenance, Task management authority, takeover | [Authorization — Task ownership](authorization.md#task-ownership) |
| Task read visibility, Space grant boundary, and one-hop related summaries | [Authorization — Task read visibility](authorization.md#task-read-visibility) |
| Worker and Agent observability | [Authorization — Worker and Agent observability](authorization.md#worker-and-agent-observability) |
| Admin Local Root, Admin CLI credential issuance, the shared Web login credential (token or chosen passphrase), browser sessions, and remote credential revocation | [Authorization — Admin credential lifecycle](authorization.md#admin-credential-lifecycle) |
| Worker pairing codes, credentials, rotation, revocation | [Authorization — Pairing and Worker credentials](authorization.md#pairing-and-worker-credentials) |
| Worker approval, inventory reporting, re-pairing | [Authorization — Worker trust and approval](authorization.md#worker-trust-and-approval) |
| Capability list (Admin-managed `capabilities` names) | [Authorization — Capability list](authorization.md#capability-list) |
| WSS TLS verification, filesystem and path safety, untrusted input | [Authorization — Transport and Filesystem Safety](authorization.md#transport-and-filesystem-safety) |
| Explicit no-sandbox Harness boundary and secrets handling | [Authorization — Non-Invasive Harness Boundary](authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox) |
| Worker topology, enrollment flow, WSS transport and frames | [Worker protocol](worker-protocol.md) |
| Worker resource metric sampling, boundary/units, best-effort delivery, latest-by-sequence projection | [Worker protocol — Worker resource metrics](worker-protocol.md#worker-resource-metrics) |
| Heartbeat-carried latest Worker metric sample, connection-scoped in-memory snapshot, freshness projection, no history route | [Hub API — Worker resource metrics](hub-api.md#worker-resource-metrics) |
| Current connection | [Worker protocol — Current connection](worker-protocol.md#current-connection) |
| Live Harness control (Append, Interrupt/Pause, Close), per-Task ordering and idle start correlation | [Worker protocol — Live Harness Control](worker-protocol.md#live-harness-control) |
| Worker lifecycle reporting (begin, settle, finish) and actionable-idle freshness | [Worker protocol — Task Lifecycle Reporting](worker-protocol.md#task-lifecycle-reporting) and [Worker protocol — Live control freshness](worker-protocol.md#live-control-freshness) |
| Wakeup and claim, handoff and idempotency | [Worker protocol — Wakeup and claim](worker-protocol.md#wakeup-and-claim) |
| Restart recovery | [Worker protocol — Restart recovery](worker-protocol.md#restart-recovery) |
| Startup configuration | [Worker protocol — Startup configuration](worker-protocol.md#startup-configuration) |
| Local control socket and Worker shutdown | [Worker protocol — Worker local state, control socket, and shutdown](worker-protocol.md#worker-local-state-control-socket-and-shutdown) |
| Adapter contract, executors, launch mode, interactive control, settlement and manual completion, startup prompt | [Harness integration](harness-integration.md) |
| Round progress file, task-wide Result file, `done`, end detection | [Harness integration — Progress and Result files](harness-integration.md#progress-and-result-files) |
| Activity capture (timeline, upload) and the raw Task archive | [Harness integration — Activity capture](harness-integration.md#activity-capture) |
| Run record and the final native execution outcome | [Harness integration — Run record and execution outcome](harness-integration.md#run-record-and-execution-outcome) |
| Round Result capture from native output, settlement output durability | [Task model — Rounds](task-model.md#rounds) |
| Deliverable Task-detail projection and HTTP Artifact/Link routes, request/response DTOs, stable errors, invalidation event | [Hub API](hub-api.md) |
| Artifact and Link read/write authorization | [Authorization — Task ownership](authorization.md#task-ownership) and [Authorization — Task read visibility](authorization.md#task-read-visibility) |
| Hub Artifact filesystem layout, SQLite metadata, size bounds and retention | [Storage, configuration, and runtime state](storage.md) |
| Worker-local Artifact staging, local control-socket operations and retry after restart | [Worker protocol — Deliverable local operations](worker-protocol.md#deliverable-local-operations) |
| Result, Progress, and activity convergence | [Harness integration — Convergence](harness-integration.md#result-progress-and-activity-convergence) |
| HTTP conventions, error body, route tables, DTO shapes | [Hub API](hub-api.md) |
| SSE mechanics and event kinds | [Hub API — Live invalidation](hub-api.md#live-invalidation) |
| Hub operations statistics, usage and latency analytics, Prometheus `/metrics` | [Hub API — Hub operations statistics](hub-api.md#hub-operations-statistics), [Usage and latency statistics](hub-api.md#usage-and-latency-statistics), [Prometheus metrics](hub-api.md#prometheus-metrics) |
| Hub outbound webhooks: static `hub.yaml` and dynamic SQLite CRUD, unified Standard Webhooks delivery, connectivity test, recent delivery receipts | [Hub Outbound Webhooks](webhooks.md) |
| Unified best-effort Notifications across Web UI, CLI Watch, MCP (`notifications/message` & `events/*`), and Webhooks | [Unified Notifications, MCP Events, and Shared Attention](mcp-events.md) |
| Global Snapshot shape | [Hub API — Global Snapshot](hub-api.md#global-snapshot) |
| Ingress bounds and shutdown behavior | [Hub API — Ingress bounds and shutdown](hub-api.md#ingress-bounds-and-shutdown) |
| `MYRLET_HOME` layout, locks, SQLite tables, Artifact filesystem layout, per-Task directory, `hub.yaml`, `worker.yaml`, environment variables, fixed constants, overridable defaults | [Storage, configuration, and runtime state](storage.md) |
| Latest in-memory Worker metric sample per connection with fixed cadence/freshness bounds (no history) | [Hub API — Worker resource metrics](hub-api.md#worker-resource-metrics) |
| Crates, binaries, client surfaces | [Platform](platform.md) |

## Distinct Identity Boundaries

Never collapse these identities into one another or let one grant the authority of another:

`taskId` and `workerId` share one opaque canonical format: exactly 16 uppercase Crockford Base32 characters (80 cryptographically random bits), with no prefix, separator, timestamp, or embedded metadata. The Hub generates both; consumers must treat them as opaque, must not parse them, and must reject a noncanonical value at every input boundary.

| Identity | Meaning |
| --- | --- |
| `taskId` | Durable logical unit of work owned by Hub; the single identity of a handoff. |
| `workerId` | One enrolled machine (16 Crockford Base32 characters, 80 random bits, never hardware-fingerprinted). |
| `slotId` | One of a Worker's derived `slot-1`…`slot-N` execution/concurrency units (not a separate Worker identity or OS sandbox). |
| `executorKind` | The configured Harness adapter kind (`claude`, `codex`, `pi`, `acp`, or `process`) selected for a Task. |
| `executionRef` | Worker-local handle to one submitted Harness process. It encodes the boot ID, the process-group ID, and the group leader's start time, so a restarted Worker can prove or disprove process identity. |

### Authorization Identities

Myrlet has two principal kinds — Worker (`worker` or `owner`) and API/Admin (per-device `admin`, `owner`, or `readonly`; Web sessions are always `admin`) — plus Hub Local Root as an operating-system capability. Their tier table, authentication rules, and per-tier authority are owned by [Authorization — Principals and permission tiers](authorization.md#principals-and-permission-tiers). Harness Session, Thread, and Workspace identifiers are **Harness-private** and are not Myrlet identities.

## Glossary

- **Task** — the durable unit of work owned by the Hub and the single identity of a Hub-to-Worker handoff.
- **Round** — one durable, Task-local interval of actual execution, numbered from `1`. It owns its Progress snapshot, Round Result and optional Usage. At most one Round is open per Task; an explicit Pause/Interrupt settles the active Round with reason `interrupted`. Owned by [Task model — Rounds](task-model.md#rounds).
- **Idle** — the durable `idle` status outside any Round after settlement or a manual no-start rejection (possibly zero Rounds). The claim and Slot remain; check `controlAvailable` before sending input. It is not suspension, requeue, Session restoration or resource release, and it does not claim that ordinary Harness or host background processes have stopped. An explicit Interrupt can return a Task to Idle while its native execution and Session remain live; its `interrupted` Round does not satisfy an Idle dependency.
- **Draft** — a Task in the `draft` status. It captures a reusable manual definition; an explicit trigger releases it under the same ID, and no successor Task is created. Automatic release is a standalone Schedule, not a Task or Draft.
- **Worker** — one enrolled machine with a stable `workerId`; every Agent and Harness inside it shares that Worker's identity and tier. Its optional display `name` is a Hub-stored attribute set by Admin, never part of `worker.yaml`.
- **Role** — a static, named Task blueprint bundling a [Named Prompt](context.md#scoped-prompts) reference, priority/routing/execution defaults, and Space/tags for one-command Task instantiation; never a replica controller. Shipped from [#389](https://github.com/myrlet/myrlet/issues/389).
- **Space Chat** — the Space-scoped linear message timeline over the unified `messages` table, routing explicit `@task:<id>` / `@role:<name>` / `@<handle>` mentions through `append` (including waking a live Task or starting its next Round from idle) and routing Task decisions and Task-sender `@owner` / `@admin` mentions into the shared Inbox, with no `@all` broadcast. Shipped from [#386](https://github.com/myrlet/myrlet/issues/386).
- **Coordinator Documents** — three fixed, globally readable, coordinator-written Markdown slots (`hub:memory`, `space:<id>:board`, `space:<id>:memory`) with optimistic locking (`expectedRevision`) and 5-revision rollback history. Shipped from [#391](https://github.com/myrlet/myrlet/issues/391).
- **Slot** — one of a Worker's `slot-1`…`slot-N` execution/concurrency units, where N is the Worker's `slots` count; not a separate Worker or OS sandbox.
- **Executor** — one of the Worker's ordered, configured Harness adapters, identified by kind (`claude`, `codex`, `pi`, `acp`, `process`) and, for a named `acp` instance, its alias; the first configured Executor is the default.
- **Harness** — the external execution runtime (Claude Code, Codex, Pi, or an ACP-compatible agent) that owns its own installation, config, credentials, Sessions, and Workspaces. The plain Process executor is not a supported production Harness: it captures no Activity and has no session.
- **Space** — a persistent logical grouping of Tasks with a stable `spaceId` and display name, optionally carrying one Markdown Prompt; never a filesystem workspace, Harness Session, sandbox, or Worker binding. Owned by [Spaces](spaces.md).
- **Prompt** — at most one optional Markdown instruction per scope, either the Hub (`hub`), one Space (`space:<id>`), or one Worker (`worker:<id>`), or an independent named key for explicit lookup. The first committed claim snapshots only the three scoped Prompts for one Task; a Role can incorporate named text into the Task at submission. Owned by [Scoped Prompts and Context](context.md).
- **Owner** — the stored owner recorded on a Task as `ownerWorkerId`; it is metadata, not an authorization boundary. `createdByWorkerId` is immutable creator provenance. Owner-tier credentials and Admin have global Task management authority, and any owner-tier Worker may take ownership.
- **Priority** — a Task's claim-order class, `high`, `normal` (default), or `low`. It orders ready `queued` Tasks for wakeup and claim (`high` before `normal` before `low`, FIFO within one priority) and never overrides dependency readiness. Owned by [Task model — Task Priority](task-model.md#task-priority).
- **Claim** — the committed assignment of one `queued` Task to one Worker and Slot, recorded in the Task's claim association when it moves to `starting` and retained through Rounds and Idle until a confirmed Finish.
- **Capability** — an Admin-listed name for an environment constraint a Harness cannot remove by itself (container/VM support, hardware, network reachability, host access, or a platform such as `xcode`); a Task may require one and a Worker may report it. Owned by [Authorization — Capability list](authorization.md#capability-list).
- **Progress** — the latest Harness-authored [step snapshot](harness-integration.md#progress-steps) for one Round; the shipped Hub Prompt asks for it, while absence remains only an observation.
- **Deliverable** — the one Task-owned container for the latest Markdown Task Result, explicitly registered Hub-managed Artifacts, and external Links. Its contract is owned by [Deliverables](deliverables.md).
- **Round Result** — the last complete assistant message or real native output captured for one Round at settlement; it is not a generated report or verdict, may be null, and is never carried across Rounds.
- **Task Result** — the one actively maintained Markdown deliverable, appendable or replaceable across Rounds; it is not a concatenation of Round Results.
- **Artifact** — a file explicitly registered by the Harness and stored by the Hub under the Task's Artifact directory.
- **Link** — an external HTTP(S) URL and optional title stored as Deliverable metadata.
- **Activity** — the best-effort [Worker projection of Harness stdout](harness-integration.md#activity-capture) into a per-Task timeline keyed by `seq`, with optional, evidence-backed Round provenance and a parent native item; items may arrive late, out of order, or not at all. The raw archive independently preserves the complete stdout.
- **Task archive** — the exact, losslessly compressed Harness stdout bytes for one Task, verified by uncompressed length and SHA-256 within fixed compressed and uncompressed bounds and downloadable by any reader with full Task visibility; the Hub stores it under `hub/archives/` and retains it through Task retention unless the operator configures optional `archiveRetentionDays`, which deletes only the file bytes while retaining audit metadata ([Storage](storage.md#retention)).
- **Run record** — one per Task: `executorKind`, the `model` the Harness emitted (`null` when absent), an observational native `sessionId`, and the logical handling `startedAtMs` / `endedAtMs` on the Worker clock. Native token usage is normalized per Round; the final native turn's optional `endOutcome` (`completed`, `failed`, or `interrupted`; absent = unknown) is retained independently of usage.
- **executionRef** — a Worker-local handle to one submitted Harness process, encoding the boot ID, process-group ID, and group-leader start time.

## Core Invariants

1. **Single authoritative Hub**: One Hub process with one local SQLite database serves its enrolled Workers. Operation of multiple Hubs or a shared database is unsupported.
2. **Execution submission authorizes execution**: There is no separate user-facing dispatch command. `submit` (and atomic `import`) moves a Task to `queued` when every declared dependency condition is already satisfied (`finished`, or for `idle` a durable idle Round or Finish), and leaves it `held` otherwise. A `draft` keeps its ID until an authorized manual trigger releases it under the same readiness rule; standalone Schedules create ordinary Tasks when due.
3. **Ten Task states, Rounds, no verdict**: `draft`, `held`, `queued`, `starting`, `running`, `idle`, `closing`, `finished`, `failed`, `cancelled`. There is no `dispatched`, `completed`, or `uncertain` Task state. `failed` records only an observed abnormal termination (`settle` with reason `terminated` or a zero-round `terminated` event), never a verdict inferred from model output; Hub never judges execution success or failure. A `draft` is not claimable and only a [manual trigger](task-model.md#draft-capture-and-manual-trigger) can release it. Rounds and Idle are the durable interaction model owned by [Task model — Rounds](task-model.md#rounds).
4. **Progress describes one Round**: The Harness may publish its steps for the current Round. The Worker relays that Round's latest snapshot to the Hub. Step statuses are observations and the Task-level view derives from all known Round snapshots. Task lifecycle and scheduling follow the [Task model](task-model.md).
5. **Finish means handling ended**: The Worker reports an ordered lifecycle sequence; `finish` is accepted only when the execution is proven gone or a definite no-launch was recorded, and it releases the claim. Lifecycle evidence is captured by the serialized driver and never depends on Activity processing, checkpoints, or upload success; missing optional telemetry is absent, never invented and never a reason to withhold a proven transition. A `terminated` settlement or a zero-round `terminated` event moves the Task to terminal `failed`, never `finished`. `finished`, `failed`, and `cancelled` are terminal; `cancelled` and `failed` are never overwritten or reopened by a later report, and `finish` after `failed` only releases the claim.
6. **One Deliverable per Task**: The Task detail projection contains one Deliverable with the Task Result, Artifacts, and Links. Task Result is the latest bounded `result.md` Markdown value maintained across Rounds; Artifacts are explicitly registered files stored by Hub; Links are external URL references. The parts update independently and never change Task status. The claiming Worker owns reporting and reconciliation. Task Result keeps its latest-value hash/stamp semantics, without Round attribution or history; Artifact and Link provenance follows [Deliverables](deliverables.md#round-provenance); confirmed Artifacts persist with the Task, independent of raw archive and Worker-directory retention.
7. **Non-invasive Harness integration**: Myrlet never modifies, forks, injects hooks/plugins/MCP servers into, or sandboxes a Harness, and never makes an extra LLM call to produce Progress, Round Result, Task Result, or Activity. It reads the Harness's own structured stdout for Activity and passive Round Result capture. Harnesses explicitly register Artifact files and Links through the local CLI; the resident Worker mediates socket reports. Because Myrlet launches Harnesses in one unrestricted mode, a Worker MUST run in an isolated VM or container.
8. **Capacity is the Slot count**: A Worker's concurrency is exactly its configured `slots` count, and one Slot runs one Task; there is no separate advisory capacity. Nothing reserves a Slot before a claim. The Hub only checks that a claim's `slotId` is within `slot-1`…`slot-N`; which Slots are busy is the Worker's local state.
9. **Idempotent handoff, no silent retries**: Worker durably registers `taskId` before invoking an adapter; replay never double-submits. A Task is claimed at most once; a business retry creates a new Task linked by `sourceTaskId`, and submitting it applies the ordinary readiness rules (`held` or `queued`). Each fired Schedule occurrence creates at most one normal Task, recorded by occurrence identity in the same transaction.
10. **Uncertainty stays visible**: Disconnects, timeouts, and missing reports never prove process termination and never synthesize terminal outcomes.
11. **Model-free control plane**: Hub, Worker, CLI, and core App require no LLM.
12. **Four-tier authorization, ownership, and current-connection control**: Hub enforces the [fixed permission tiers](authorization.md#principals-and-permission-tiers) on the authenticated principal. `readonly` grants global observation, including SSE, but no writes or Admin-only reads. Task owner assignment is ownership metadata, not an authorization boundary; creator provenance is immutable, there are no effective-owner checks, and Owner-tier credentials plus Admin may manage any Task. A `worker`-tier principal's Task reads follow its claim and per-Space grants (`read` reads Tasks in the Space; related edges never bypass the Space boundary), claim admission requires Space `collaborate`, and live Append/Interrupt/Close additionally accepts Space `collaborate`; revocation never strands an existing claim. Owner has global Task reads and Worker/Agent observability, unrestricted by Space grants. Admin owns Worker and system administration. Remote Admin access uses independently revocable per-device CLI credentials issued by an authenticated Admin operation (including the Web Admin session) or one shared Web login credential (random token or chosen passphrase) that issues separate browser sessions; Hub Local Root is available only through the trusted local operating-system administrator identity and is never accepted over HTTP. All authorization is enforced server-side. Worker-originated claims and execution reports remain bound to the actual Worker credential; no API/CLI credential or Web session can impersonate a Worker. Control-plane mutations retain constant-time SHA-256 bearer verification, `Idempotency-Key`, one in-memory current WSS connection per Worker with its `connectionId` token required on every Worker HTTP write while a live WSS connection exists (a pull Worker with no live connection uses direct-HTTP mode with its Worker credential alone, fenced and re-checked against connection installation), monotonic `observedAtMs` stamps, ordered lifecycle `seq` reports with idempotent ACK, `seq`-keyed Activity upserts, single-writer precondition checks, and the unique claim. Deliverable reads follow full Task visibility; Artifact and Link writes are accepted only from the claiming Worker.
13. **One process per data root**: Hub and Worker each hold an exclusive, non-blocking OS file lock (`hub/hub.lock`, `worker/worker.lock`) for the process lifetime. A second process on the same `MYRLET_HOME` fails to start instead of sharing or corrupting state.
14. **Code is a liability**: Keep the smallest responsibility, schema, and state space that satisfies these invariants.

## Explicit Non-Goals (Cut from Baseline)

To prevent over-engineering in `0.1.0`, the following are explicitly **excluded** from this contract:

- Arbitrary configurable RBAC, custom permission scopes, multi-tenant isolation, explicit Task Assignment records / grant tokens, and per-Agent credentials. Myrlet uses only fixed `worker` / `owner` / `readonly` / `admin` tiers and Task owner assignment as ownership metadata.
- Multi-stage credential issuance, Device Authorization, per-Task or per-claim approval, approval workflows, Hub self-service configuration history or rollback, deterministic credential seed derivation, and proxy `X-Forwarded-For` rate limiters.
- Priority scheduling beyond the fixed `high`/`normal`/`low` claim order (no weighted scores, aging, preemption, or deadlines), priority validation ceremony, per-user mailboxes, and durable/guaranteed general notification delivery. Myrlet provides only the lightweight, best-effort unified Notifications model in [Unified Notifications, MCP Events, and Shared Attention](mcp-events.md) and [Hub Outbound Webhooks](webhooks.md); callers always read authoritative state before acting.
- General cron expressions, calendar/event triggers, shell cron, PR watchers, automatic Dev/QA loops, Hub-managed Role replica pools / reconcilers, or abstract Task entities. Myrlet exposes only the fixed standalone Schedule model with one-shot or whole-interval repeats (static submit-time [Roles](collaboration.md#roles-and-readable-handles) are a blueprint convenience, not an abstract runtime entity).
- `GET /v1/work`, `GET /v1/history`, `POST /v1/matches/preview`, `POST /v1/task-bundles/preview`, Queue Intent stale reauthorization, and SHA-256 view-fingerprint / signed pagination cursors.
- A general `dispatch` operation, Hub-side offer/accept/release handoff states, refusal codes, candidate polling loops, hidden scheduling scores, automatic fallback, and capability relaxation.
- Result revision counters, Result history, multi-writer conflict resolution, content CAS, and separate "missing" vs "clear" business states.
- Deliverable status, approval, acceptance, verification, Artifact revision history, global content-addressed storage, cross-Task deduplication, external object storage, and automatic workspace/repository scanning.
- `worker.reconciliation_query` / `hub.reconciliation` paginated scans, cancel report-fingerprint refusal state machines, 60-second `offer_acceptance_overdue` heartbeat sweeps, and 3-table polling Outbox workers.
- Worker-managed Git worktree leases, toolchain/SDK probing or Harness installation/profile management in Worker Core, Harness-owned Session storage/Workspace management, cross-Task native Session discovery/read/resume or migration, native Session backup or file location, parked Slot waiting for an outstanding native user-input response (distinct from a settled manual execution waiting for a new turn), native user-input/approval request relays, Web UI Task or live-Harness control mutations, and Model Proxy routes.
- Task or relationship mutation through a Graph / Work Atlas canvas editor, Saved Views, static topology diagrams, and production-bundled demo fixtures or component galleries.
- Space-to-Worker binding, Worker affinity, per-Space Worker pools, and filesystem/worktree/sandbox management behind a Space.
