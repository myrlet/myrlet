# Local Runtime, Workspace Boundaries, and Clients

## Data Root (`MYRLET_HOME`)

`MYRLET_HOME` is the single local data root for Myrlet-owned state. Set an explicit absolute path on a local filesystem, outside any Git checkout (e.g., `/var/lib/myrlet` or `$HOME/.local/share/myrlet`). Hub and Worker are separate OS processes; they may share one `MYRLET_HOME` on the same Host or run on different Hosts without a shared filesystem.

```text
MYRLET_HOME/
├── hub/
│   ├── hub.yaml             # optional Hub configuration (bindAddr, uiEnabled, shutdownTimeoutMs)
│   ├── hub.lock             # exclusive single-instance lock (0600)
│   └── hub.sqlite           # single SQLite database (0600, holds hubId)
└── worker/
    ├── worker.yaml          # Worker Slots, capabilities, and Executors
    ├── credentials.json     # Hub-issued Worker credential binding (0600)
    ├── worker.lock          # exclusive single-instance lock (0600)
    ├── control.sock         # local CLI control channel (0600)
    └── tasks/<taskId>/      # 0700, created by the Worker
        ├── task.json        # Worker-private record
        ├── progress.json    # Harness-written
        ├── result.md        # Harness-written
        ├── events.jsonl     # Harness stdout (structured output)
        └── stderr.log       # Harness stderr
```

- Harness binaries, configs, Provider Credentials, Sessions, and Workspaces live **outside** `MYRLET_HOME` and are owned by the Harness/operator.
- Default logs write to `stdout`/`stderr` for external supervisors (`systemd`, `launchd`, Docker).
- Hub configuration is YAML at `hub/hub.yaml` and accepts only `bindAddr`, `uiEnabled`, and `shutdownTimeoutMs`; every other bound is a fixed constant. Environment variables (`MYRLET_HOME`, `MYRLET_ADMIN_TOKEN`, `MYRLET_HUB_BIND`, `MYRLET_HUB_UI`, `MYRLET_HUB_SHUTDOWN_TIMEOUT_MS`, `MYRLET_HUB_URL`, `MYRLET_HUB_CA_FILE`, `MYRLET_WORKER_SHUTDOWN_TIMEOUT_MS`) keep their behavior and are not extended.
- The Hub installation ID `hubId` lives in the SQLite `hub_settings` row, not in a separate file.

## Single-Instance Locks

- `hub/hub.lock` and `worker/worker.lock` (`0600`) are exclusive, non-blocking OS file locks held for the process lifetime and released by the kernel on any exit, so no stale-lock cleanup is needed.
- `hub`, `worker`, and `worker pair` take their lock before touching any state and exit non-zero naming the holder's PID if it is taken. `worker check-config` and `myrlet` do not lock.
- The control socket is unlinked and bound only after the lock is held.
- `MYRLET_HOME` must be on a local filesystem.

## Hub SQLite Concurrency Model

- Hub uses **one local SQLite database** in WAL mode (`PRAGMA foreign_keys = ON`, bounded `busy_timeout`).
- Synchronous `rusqlite` work MUST NOT block Tokio async scheduler threads: wrap the single writer connection behind a one-permit semaphore + `tokio::task::block_in_place` on the multi-thread Tokio runtime (running inline only on current-thread test runtimes). Do not introduce separate actor threads, connection pools, or external message brokers.

### Tables

| Table | Holds |
| --- | --- |
| `tasks` | Task definition and relationship fields, status, owner, claim fields (`claimedWorkerId`, `slotId`, `executorId`, `claimedAtMs`, `cancelState`, `cancelReason`), Result (`resultMarkdown`, `resultSha256`, `resultRecordedAtMs`), `harness_summary`, and timestamps. No `version`. |
| `task_deps` | Sibling dependency edges. |
| `task_progress` | One latest Progress row per Task (`task_id`, `observedAtMs`, `text`, `firstAcceptedAtMs`). |
| `task_tool_calls` | Append-only Tool Calls (`task_id`, `seq`, `name`, `input`, `output`, `is_error`). |
| `workers` | Server-controlled `permissionTier` (`worker` or `owner`), approval, revoked state, both configuration snapshots (`reported_config_json` + `reported_config_sha256`, `applied_config_json` + `applied_config_sha256`), token hash, and last-seen. |
| `hub_settings` | Singleton row with `require_worker_approval`, `require_configuration_apply`, and `hub_id`. |
| `enrollment_codes` | Short-lived one-time pairing codes. |
| `hub_events` | Append-only `seq`, `kind`, `payload_json`, `created_at_ms` event log. |
| `idempotency_keys` | Replayed submit/import/coordination requests. |

The `workers` row holds the server-controlled `permissionTier` (`worker` or `owner`), approval, and the Reported/Applied Config snapshots with their SHA-256 hashes. New pairing defaults to `worker`; only Admin can change the tier. Trust decisions, configuration applies, and their associated Pair or tier change are serialized by the existing SQLite writer. Pending configuration is derived from a reported/applied hash mismatch and is never stored.

## Workspace Layout and Crate Boundaries

Myrlet uses single-word directory names under `crates/` and `apps/`, shipping three binaries over four shared crates with strict one-way dependencies (zero duplicated domain vs. wire structs):

```text
crates/protocol (myrlet-protocol: canonical Task, IDs, enums, HTTP/WSS DTOs & path safety)
   ▲
   ├── crates/store  (myrlet-store: Hub SQLite persistence & append-only event log)
   ├── crates/worker (myrlet-worker: Worker per-Task local records, Progress watch, thin Harness adapters, activity parsers)
   └── crates/client (myrlet-client: transport-neutral native + WASM HTTP/SSE Client SDK)
         ▲
         └── apps/
             ├── apps/hub    (pkg: myrlet-hub,           bin: hub)
             ├── apps/worker (pkg: myrlet-worker-daemon, bin: worker)
             └── apps/cli    (pkg: myrlet-cli,           bin: myrlet)
```

- No library crate depends on an app crate. `apps/cli` and `crates/client` MUST NOT depend on any GUI framework.
- `apps/web` (React/TypeScript/Vite) builds to `apps/web/dist`, which the `hub` build script embeds into the `hub` binary at compile time (no runtime filesystem dependency). The same-origin Web UI is **enabled by default**; disable it with `MYRLET_HUB_UI=false` or `uiEnabled = false` in `hub/hub.yaml`. A build without `apps/web/dist` still compiles and serves API-only (UI paths return the JSON `404 NotFound`).
- Binary names (`hub`, `worker`, `myrlet`) map 1:1 to the [`Dockerfile`](../../Dockerfile) build targets, so a release never ships a container whose entrypoint disagrees with its package.
- Three images are published from those targets: `ghcr.io/myrlet/hub` (Hub plus the built-in Web UI), `ghcr.io/myrlet/worker` (Worker only), and `ghcr.io/myrlet/myrlet` (all-in-one local/homelab image with Hub + built-in Web UI + auto-paired local Worker).
- Keep modules cohesive and cleanly decoupled (target **<= 300–400 LOC** per production `.rs` file; split distinct domain responsibilities instead of building monolithic files).
- Production builds MUST NOT bundle test fixtures, demo datasets, or developer component galleries.

## Client Surfaces

All clients are thin presentation/automation shells over the Hub HTTP/SSE API; none owns a second Task state machine or scheduler. The Hub evaluates the credential's actual permission tier for every operation.

V1 (`0.1.0`) ships **three pure-Rust binaries** (`hub`, `worker`, `myrlet`), the same-origin **Web UI** compiled into `hub` from `apps/web`, and one Agent Skill.

| Surface | Binary / Crate | V1 Scope and authorization |
| --- | --- | --- |
| **CLI** | `myrlet` (`apps/cli`) | Supports all three tiers. A `worker`-tier Worker credential is limited to its claimed Task and direct related-Task summaries plus execution-local commands. An `owner`-tier Worker credential adds global Task reads and Task coordination subject to Task ownership, plus Worker/Agent observability. The Admin token adds Worker and system administration. The CLI does not grant or infer authority; Hub checks every operation. |
| **Shared Client SDK** | `myrlet-client` (`crates/client`) | One `Client` over `native` (`reqwest`/Tokio) and `wasm` (`fetch`) transports using canonical `myrlet-protocol` DTOs. Any non-CLI application using it must authenticate as Admin. |
| **Web UI** | `apps/web` → embedded in `hub` | React/TypeScript/Vite app compiled and embedded into the `hub` binary at build time and served same-origin: zero CORS, strict CSP, Admin credential in memory only. All Web UI access requires Admin. Scope: Hub connection, **List and read-only Board**, **Task Detail** (hierarchy, dependencies and blockers, claim, latest Progress, latest Result Markdown, Tool Calls, Summary), and Worker/pairing management. |
| **Agent Skill** | [skills/myrlet/SKILL.md](../../skills/myrlet/SKILL.md) | Concise CLI operating instructions for external Agents and Harnesses. The Agent uses its Worker's credential and inherits the Worker's `worker` or `owner` tier; there is no separate Agent credential. |

### Tiered CLI authorization

- Worker and Owner operations authenticate with the Hub-issued Worker credential stored under `MYRLET_HOME/worker/credentials.json`. The Hub determines whether that Worker has `worker` or `owner` permission.
- Admin operations authenticate with `MYRLET_ADMIN_TOKEN`. The Admin token is a separate principal and cannot be used for Worker claims or Worker-originated Progress/Result/Finish/Activity reports.
- Worker-tier CLI reads are restricted to the Worker's claimed Task and one-hop related-Task summaries. Owner-tier CLI can read global Tasks, Workers, and reported Agent runtime status, and perform the Task coordination operations defined by the Task Model subject to ownership.
- Insufficient permission returns an explicit authorization error from Hub; CLI commands do not bypass server-side checks.

### Worker trust operations

`myrlet workers show <worker-id>` is available to Owner and Admin for Worker status and scheduling observation. Owner sees operational status, scheduling-relevant inventory, and the reported/applied configuration hashes; Admin also sees administration-only fields. `myrlet workers config show <id>` prints both snapshots with their hashes, and `myrlet workers config apply <id> --config-sha256 <hash>` applies the reported configuration when the hash matches. The following operations require Admin: `workers enroll`, `workers rotate`, `workers revoke`, `workers approve`, `workers config apply`, and `workers permission set <worker-id> --tier worker|owner`. The permission command changes the server-stored Worker tier; it does not create a new credential or Agent identity. Each command supports `--json`.

The Workers page identifies and filters pending Workers and offers Approve and Revoke. The Web Settings **Security & Trust** group edits the `requireWorkerApproval` and `requireConfigurationApply` policies and can apply a Worker's reported configuration. The Workers page and Security & Trust settings are Admin-only; the Web UI cannot be used with Worker-tier or Owner-tier credentials. The CLI mirrors the policies as `myrlet policy show` and `myrlet policy set [--auto-approve <bool>]`, where `--auto-approve true` clears `requireWorkerApproval`; an omitted flag leaves the policy unchanged.

### Execution-local CLI commands

`done <task-id>`, `result check <task-id>`, `result sync <task-id>`, and `result status <task-id>` take no Hub credential. They write one JSON request to `worker/control.sock` under `MYRLET_HOME` and read one `LocalReply`. Each reply separates **local receipt** (the Worker received and acted on the command) from **Hub confirmation** (the Hub stored the resulting value); `result status` reports `equal`, `different`, `missing_locally`, `missing_remotely`, `absent`, or `unknown` (Hub unreachable) and never writes. A Task ID the Worker never registered is rejected locally, so a stale command cannot act on a newer Task reusing the same Slot.

### Desktop Shell (next iteration)

Planned, not shipped in V1:

- **Desktop shell** — an optional Tauri 2 wrapper in a later iteration, hosting the same embedded Web UI as a native window without forking the web surface. As a non-CLI client, it requires Admin.
- **Owner Agent (optional, BYOK)** — a future graphical Client MAY offer an optional BYOK Owner Agent (e.g., via Pi SDK) running strictly at the Client boundary through ordinary Hub APIs; it MUST NEVER become a Hub, Worker, CLI, or core Client dependency. If the Owner Agent runs inside a Worker, it uses that Worker's identity and tier.
- **Out of scope** — graph editing and workflow builders, saved view managers, and static login diagrams.
