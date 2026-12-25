# Platform: Crates, Binaries, and Clients

This document owns the Cargo workspace layout, crate boundaries, shipped binaries and images, and the client surfaces. Authorization semantics are owned by [Authorization](authorization.md); exact CLI syntax is owned by the [CLI reference](../../skills/myrlet/references/cli.md); on-disk state and configuration are owned by [Storage, configuration, and runtime state](storage.md).

## Cargo Workspace Layout and Crate Boundaries

The Cargo workspace `[workspace.package].version` is the single canonical project release version shared by Hub, Worker, CLI, and every crate. There are no independent storage, record, snapshot, HTTP API, or Worker protocol versions. Myrlet uses single-word directory names under `crates/` and `apps/`, shipping four binaries over six shared crates with strict one-way dependencies (zero duplicated domain vs. wire structs):

```text
crates/protocol (protocol: canonical Task, IDs, enums, HTTP/WSS DTOs & path safety)
   ▲
   ├── crates/sdk    (worker-sdk: native Worker↔Hub communication — verified TLS, WSS framing, HTTP claim/reporting, connect/hello/welcome handshake, reconnect backoff, and origin-bound credential pairing/storage)
   ├── crates/store  (store: Hub SQLite persistence)
   ├── crates/worker (execution: Worker per-Task local records, Progress watch, thin Harness adapters, Activity/run parsers, and shared Worker configuration)
   └── crates/client (client: transport-neutral HTTP/SSE operation layer + native reqwest/Tokio transport)
         ▲
         └── apps/
             ├── apps/hub    (pkg: hub,    bin: hub)
             ├── apps/worker (pkg: worker, bins: worker and myrlet-shim) — the daemon entrypoint over `execution` and `worker-sdk`, plus the standalone lightweight per-Task shim
             └── apps/cli    (pkg: myrlet, bin: myrlet) — depends on `client`, `execution`, and `worker-sdk`

crates/transport (http-transport: shared native HTTP/TLS policy — verified TLS and CA trust, no environment proxy or redirects, fixed timeouts, bounded reads, and sanitized transport errors)
   ▲
   ├── crates/sdk
   └── crates/client
```

- No library crate depends on an app crate. `apps/cli` and `crates/client` MUST NOT depend on any GUI framework.
- `worker-sdk` owns the reusable Worker-side Hub communication library: TLS certificate verification, WSS transport and frame encoding, HTTP claim and reporting, the registration hello/welcome handshake, the reconnect backoff policy, and origin-bound credential pairing and storage. Its workspace dependencies are `protocol` and the shared `http-transport` policy crate. `HubReporter::post_lifecycle(connection_id, task_id, report)` submits one ordered report and returns a `LifecycleReceipt`. The separate `client` crate provides Task reads via `rounds`, `round`, and `get_task_activity`; Activity is Task-global with no Round query filter, so callers filter client-side by each item's optional `roundNumber`. It owns no Task lifecycle decision, Harness adapter, local Task store, execution, cancellation, or process recovery: the execution driver decides transitions, and the SDK only transports them. This keeps #296's execution-independent boundary intact.
- `http-transport` is a thin internal native transport policy shared by `client` and `worker-sdk`; it owns verified TLS roots and CA parsing, environment-proxy and redirect refusal, the fixed connect/request timeouts, bounded response reads, and sanitized transport error classification. It depends on no Hub DTO or protocol crate and owns no Task or Worker behavior.
- `execution` owns Worker execution and the shared `WorkerConfig`: per-Task local records, Progress/Result watch, Harness adapters, Activity/run parsers, and process recovery. `apps/cli` and `apps/worker` both consume its configuration surface; the official Worker remains the only owner of the Hub session and execution lifecycle.
- `worker-sdk` is an internal workspace library. The [Worker protocol](worker-protocol.md) still requires the existing Executor kinds and claim rules. The official Worker owns native control and durable registration before launching a Harness. Third-party executors remain outside `0.1.0`.
- `protocol` also hosts native-only protocol helpers (filesystem and path-safety checks) that are not usable on a browser target. Because `0.1.0` is native-only, that does not constrain the shipped crates; a browser target would be a future contract change.
- Production builds MUST NOT bundle test fixtures, demo datasets, or developer component galleries.

## Binaries and Images

Binary names (`hub`, `worker`, `myrlet-shim`, `myrlet`) map 1:1 to the [`Dockerfile`](../../Dockerfile) build outputs and platform release assets, so a release never ships a container whose entrypoint disagrees with its package. Three images are published from those binaries; `myrlet-shim` is packaged inside the `worker` and `myrlet` images:

| Image | Contents |
| --- | --- |
| `ghcr.io/myrlet/hub` | Hub plus the built-in Web UI, and `myrlet` for in-container administration. |
| `ghcr.io/myrlet/worker` | Worker only, plus `myrlet-shim` for per-Task interactive Harness control and `myrlet` for Harnesses running inside the container. |
| `ghcr.io/myrlet/myrlet` | All-in-one local/homelab image: Hub, built-in Web UI, an auto-paired local Worker, and `myrlet-shim`. |

`myrlet-shim` is a standalone lightweight per-Task shim executable with no Hub, WSS, HTTP, or SQLite client. A Worker prefers a sibling or `PATH` `myrlet-shim` and falls back to its internal `worker shim` subcommand; the shim protocol and fallback rule are owned by [Worker protocol — Worker local state, control socket, and shutdown](worker-protocol.md#worker-local-state-control-socket-and-shutdown).

## Embedded Web UI

`apps/web` (React/TypeScript/Vite) builds to `apps/web/dist`, which the `hub` build script embeds into the `hub` binary at compile time (no runtime filesystem dependency). UI serving, the `uiEnabled` toggle, and the API-only fallback are owned by [Hub API — Embedded Web UI](hub-api.md#embedded-web-ui-admin-only). The visual and interaction system is owned by [UI Design System](../contributing/design.md#web-ui-design-system).

### Web Surface Boundary: Observe + Light Actions

The embedded Web UI is intentionally **observation-first with light, low-ceremony actions** rather than a full CRUD or authoring workbench. Heavy creation, orchestration, and scripting belong to the `myrlet` CLI and Owner Agents:

| Domain | In Scope for Web (Observe + Light Actions) | Reserved for CLI / Owner Agents (Out of Web Scope) |
| --- | --- | --- |
| **Tasks & Schedules** | Full read-only monitoring (Topology, By Worker, List, Task Detail, Rounds, Activity, Result, Usage, Artifacts/Links download). | Task submission, Bundle import, Draft creation/editing, dependency/graph mutation, live Harness orchestration, and Standalone Schedule authoring. |
| **Inbox & Space Chat** | Reading the shared Inbox and shipped Space Chat timeline ([#386](collaboration.md#space-chat-and-unified-messages)); light actions: read markers, one-shot `#353` decision responses, and Admin/Owner Space Chat nudges using `@task:<id>`, `@role:<name>`, or `@<handle>` routed through the ordinary Task `append` control path to wake a live Task (including starting the next Round from idle). | Bulk forwarding, custom routing loops, and automated watch/dispatch pipelines. |
| **Coordinator Docs** | First-class Markdown reading and editing of `Space Board`, `Space Memory`, and `Hub Memory` ([#391](collaboration.md#coordinator-only-memory-and-space-board)), with optimistic `expectedRevision` writes and 5-revision rollback/restore. | Automated large-scale synthesis or cross-Space memory compaction. |
| **Fleet & Spaces** | Viewing Worker health, metrics, grants, Prompts, and shipped Roles; light administration: Worker approve/revoke, Space catalog & grant updates, scoped Prompt edits, capability list, Security & Trust policy, and Admin device credential issuance. | Bulk Worker provisioning, `worker.yaml` authoring, and scripted fleet scaling. |

New Web UI features must satisfy this boundary: prefer clear observability and minimal-friction human intervention over complex forms or workflow builders.

## Client Surfaces

All clients are thin presentation/automation shells over the Hub HTTP/SSE API; none owns a second Task state machine or scheduler. The Hub evaluates the credential's actual permission tier for every operation.

Release `0.1.0` ships the four pure-Rust binaries above, the same-origin Web UI compiled into `hub`, and one Agent Skill.

| Surface | Binary / Crate | Scope |
| --- | --- | --- |
| **CLI** | `myrlet` (`apps/cli`) | Primary CLI-first Task management, Worker-local setup, execution-local reporting, read-only diagnostics (`myrlet doctor`), version identity (`myrlet version`), offline shell completion generation (`myrlet completions`), and administration surface including backup, prune, and offline restore across all three tiers; Hub enforces each Hub operation. `apps/cli` exposes Worker configuration validation over `execution` and pairing and credential import over `worker-sdk`; `apps/worker` is the daemon startup binary. Exact syntax and per-command credentials: [CLI reference](../../skills/myrlet/references/cli.md). |
| **Shared Client SDK** | `client` (`crates/client`) | One `Client` over the native `reqwest`/Tokio transport using canonical `protocol` DTOs. A programmatic client may authenticate with a `worker`, `owner`, or `admin` credential. There is no browser transport and `wasm32-unknown-unknown` is not a supported target. The Worker uses `worker-sdk` for claims and reports with the live WSS connection token. |
| **Web UI** | `apps/web` → embedded in `hub` | React/TypeScript/Vite app served same-origin: zero CORS, strict CSP, the shared Web login credential (random token or chosen passphrase) is submitted at the native login form, which issues a separate opaque browser session carried in a persistent HttpOnly cookie. All Web UI access requires Admin. Scope: Hub connection with resumable SSE (`after_event` + `epoch`), lightweight best-effort real-time Notification alerts/badges mapped from the shared event stream, read-only Task and Schedule monitoring (Canvas, List, and Task Detail inspector: hierarchy, dependencies and blockers, claim, Task lifecycle status with distinct idle/offline and active/idle time, derived Round statistics, Round history with per-Round Progress and Result, the Task-wide Result, Artifacts and Links, the Activity timeline grouped under Rounds where evidence supports it, run facts, and raw archive download), shared Inbox and Space Chat collaboration (including explicit Admin mentions of `@task`, `@role`, or `@handle` routed through Task `append`), coordinator Document reading/editing with 5-revision rollback, a Prompts view that creates, edits, and deletes the one Prompt of each scope while labeling the Hub text as the Myrlet default or customized and showing UI-only help for empty Space/Worker scopes, shipped Role viewing, Worker/pairing management, Space catalog and grants, the Capability list, Security & Trust policy, and Admin device approval. Task submission, lifecycle mutations, standalone Schedule authoring, and direct live Harness controls belong to the CLI or Owner Agents, not the Web UI. |
| **Stdio MCP Server** | `myrlet mcp` (`apps/cli`) | Opt-in stdio MCP JSON-RPC 2.0 server reusing the shared `client` operation layer and the CLI's current credential selection. It exposes core Task, Space Chat, Inbox, coordinator Document, Owner brief (`myrlet_owner_brief`), attention-watch, stats, Worker, Role, and Worker-execution tools without adding Hub routes, permissions, state, or credentials, and may forward live high-signal hints as standard MCP `notifications/message` frames. Its `initialize` result directs clients to read `doc:space:<space>:memory` and `doc:space:<space>:board` before submitting or coordinating in a Space and explicitly warns that all notifications are best-effort hints requiring authoritative reads before acting. `stdout` carries only protocol frames, and diagnostics go to `stderr`. Myrlet does not inject or configure this server into any Harness. |
| **Agent Skill** | [skills/myrlet/SKILL.md](../../skills/myrlet/SKILL.md) | Concise CLI operating instructions for external Owner Agents and execution Harnesses. An Agent runs under the Worker's OS identity and inherits the Worker's `worker` or `owner` tier; there is no separate Agent credential and none is injected into its environment. Execution-local commands take no Hub credential, while commands that use the Hub authenticate with the Worker credential the Worker holds; see [Authorization — Non-Invasive Harness Boundary](authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox). |

### Execution-local CLI commands

`context`, `progress`, `result`, `attach`, `detach`, `link`, `unlink`, and `done` take no Hub credential. They write one JSON request to `worker/control.sock` under `MYRLET_HOME` and read one `LocalReply` (see [Worker protocol — Worker local state, control socket, and shutdown](worker-protocol.md#worker-local-state-control-socket-and-shutdown)). The local `progress` command resolves the current Round safely and writes that Round's Progress; a delayed write can never be attributed to a newer Round. Commands that do use the Hub (`list`, `show`, `rounds`, `activity`, `watch`, `append`, `close`, `submit`, and similar) authenticate with the Worker credential the Worker holds; the execution-local commands above never require one. `context <task-id>` returns the complete Context captured by the committed claim in one call, never current Hub values, and works while the Hub is unreachable and after a restart. Its format and bounds are owned by [Scoped Prompts and Context](context.md#context); the Deliverable commands by [Deliverables](deliverables.md). Exact flags and reply semantics are owned by the [CLI reference](../../skills/myrlet/references/cli.md#execution).

Hub-facing CLI observation of Rounds follows the #302 contract: `myrlet rounds TASK` pages ascending, `myrlet show TASK --round N` reads one Round, `myrlet activity TASK` reads the Task-global Activity timeline without a Round filter (callers filter client-side by each item's `roundNumber`), `myrlet watch TASK --until idle` waits only for a current actionable idle, `myrlet watch TASK --round N` waits for that Round to be durably settled, and `myrlet append TASK --message … --after-round N --wait` correlates the accepted request and its Round through the reply, never through a prior idle. A stale idle never satisfies a new wait. Exact syntax and exit semantics remain owned by the CLI reference.

### Desktop Shell (next iteration)

Planned, not shipped in `0.1.0`:

- **Desktop shell** — an optional Tauri 2 wrapper in a later iteration, hosting the same embedded Web UI as a native window without forking the web surface. As a human UI client, it requires Admin.
- **Owner Agent (optional, BYOK)** — a future Web or Desktop client MAY offer an optional client-boundary BYOK Owner Agent (for example via Pi SDK, supporting mobile or hosts without a local Harness) that holds the user's conversation and drives the Hub strictly through ordinary `myrlet` CLI / Client operations while keeping Task views a read-only monitor; it MUST NEVER become a Hub, Worker, CLI, or core Client dependency. If the Owner Agent runs inside a Worker, it uses that Worker's identity and tier.
- **Out of scope** — graph editing and workflow builders, saved view managers, and static login diagrams.
