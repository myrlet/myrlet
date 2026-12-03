# Platform: Crates, Binaries, and Clients

## Cargo Workspace Layout and Crate Boundaries

Myrlet uses single-word directory names under `crates/` and `apps/`, shipping three binaries over four shared crates with strict one-way dependencies (zero duplicated domain vs. wire structs):

```text
crates/protocol (myrlet-protocol: canonical Task, IDs, enums, HTTP/WSS DTOs & path safety)
   ▲
   ├── crates/store  (myrlet-store: Hub SQLite persistence & append-only event log)
   ├── crates/worker (myrlet-worker: Worker per-Task local records, Progress watch, thin Harness adapters, Activity/run parsers)
   └── crates/client (myrlet-client: transport-neutral HTTP/SSE operation layer + native reqwest/Tokio transport)
         ▲
         └── apps/
             ├── apps/hub    (pkg: myrlet-hub,           bin: hub)
             ├── apps/worker (pkg: myrlet-worker-daemon, bin: worker)
             └── apps/cli    (pkg: myrlet-cli,           bin: myrlet)
```

- No library crate depends on an app crate. `apps/cli` and `crates/client` MUST NOT depend on any GUI framework.
- `myrlet-protocol` also hosts native-only protocol helpers (filesystem and path-safety checks) that are not usable on a browser target. Because V1 is native-only, that does not constrain the shipped crates; a browser target would be a future contract change.
- `apps/web` (React/TypeScript/Vite) builds to `apps/web/dist`, which the `hub` build script embeds into the `hub` binary at compile time (no runtime filesystem dependency). The same-origin Web UI is **enabled by default**; disable it with `uiEnabled: false` in `hub/hub.yaml` (see [Configuration](configuration.md#hubyaml)). A build without `apps/web/dist` still compiles and serves API-only (UI paths return the JSON `404 NotFound`).
- Binary names (`hub`, `worker`, `myrlet`) map 1:1 to the [`Dockerfile`](../../Dockerfile) build targets, so a release never ships a container whose entrypoint disagrees with its package.
- Three images are published from those targets: `ghcr.io/myrlet/hub` (Hub plus the built-in Web UI), `ghcr.io/myrlet/worker` (Worker only), and `ghcr.io/myrlet/myrlet` (all-in-one local/homelab image with Hub + built-in Web UI + auto-paired local Worker).
- Keep modules cohesive and cleanly decoupled (target **<= 300–400 LOC** per production `.rs` file; split distinct domain responsibilities instead of building monolithic files).
- Production builds MUST NOT bundle test fixtures, demo datasets, or developer component galleries.

On-disk state, SQLite tables, and locks live in [Storage](storage.md); configuration keys and constants live in [Configuration](configuration.md).

## Client Surfaces

All clients are thin presentation/automation shells over the Hub HTTP/SSE API; none owns a second Task state machine or scheduler. The Hub evaluates the credential's actual permission tier for every operation.

V1 (`0.1.0`) ships **three pure-Rust binaries** (`hub`, `worker`, `myrlet`), the same-origin **Web UI** compiled into `hub` from `apps/web`, and one Agent Skill.

| Surface | Binary / Crate | V1 Scope and authorization |
| --- | --- | --- |
| **CLI** | `myrlet` (`apps/cli`) | Supports all three tiers. A `worker`-tier Worker credential is limited to its claimed Task and direct related-Task summaries plus execution-local commands. An `owner`-tier Worker credential adds global Task reads and Task coordination subject to Task ownership, plus Worker/Agent observability. The Admin token adds Worker and system administration. The CLI does not grant or infer authority; Hub checks every operation. |
| **Shared Client SDK** | `myrlet-client` (`crates/client`) | One `Client` over the native `reqwest`/Tokio transport, using canonical `myrlet-protocol` DTOs. A programmatic client may authenticate with a `worker`, `owner`, or `admin` credential; the Hub enforces authorization per route. There is no browser transport and `wasm32-unknown-unknown` is not a supported target. Worker-originated claim and report writes carry the live WSS connection token and belong to the Worker daemon, not the SDK. |
| **Web UI** | `apps/web` → embedded in `hub` | React/TypeScript/Vite app compiled and embedded into the `hub` binary at build time and served same-origin: zero CORS, strict CSP, Admin credential in memory plus a two-hour origin-bound `sessionStorage` session. All Web UI access requires Admin. Scope: Hub connection, **List and read-only Board**, **Task Detail** (hierarchy, dependencies and blockers, claim, latest Progress, latest Result Markdown, the Activity timeline, the run record, Summary), and Worker/pairing management. |
| **Agent Skill** | [skills/myrlet/SKILL.md](../../skills/myrlet/SKILL.md) | Concise CLI operating instructions for external Agents and Harnesses. The Agent uses its Worker's credential and inherits the Worker's `worker` or `owner` tier; there is no separate Agent credential. |

### Tiered CLI authorization

- Ordinary read and coordination commands prefer a nonempty `MYRLET_ADMIN_TOKEN` when explicitly present; otherwise they authenticate with the Hub-issued Worker credential stored under `MYRLET_HOME/worker/credentials.json`. The Hub determines whether that Worker has `worker` or `owner` permission. Execution-local commands continue to use the local control socket.
- Admin operations authenticate with `MYRLET_ADMIN_TOKEN`. The Admin token is a separate principal and cannot be used for Worker claims or Worker-originated Progress/Result/Finish/Activity reports.
- Worker-tier CLI reads are restricted to the Worker's claimed Task and one-hop related-Task summaries. Owner-tier CLI can read global Tasks, Workers, and reported Agent runtime status, and perform the Task coordination operations defined by the Task Model subject to ownership.
- Insufficient permission returns an explicit authorization error from Hub; CLI commands do not bypass server-side checks.

The tier model itself is owned by [Authorization — Principals and permission tiers](authorization.md#principals-and-permission-tiers).

### Worker trust operations

`myrlet workers show <worker-id>` is available to Owner and Admin for Worker status and scheduling observation. Owner sees operational status, scheduling-relevant inventory, the Worker `name`, `roles`, and `permissionTier`, and any derived `unknownCapabilities`; Admin also sees administration-only fields. The following operations require Admin: `workers enroll`, `workers rotate`, `workers revoke`, `workers approve`, and `workers update <id> [--permission-tier worker|owner] [--name <name>] [--role <role>]`. `workers update` sets any present Worker attribute fields — permission tier, display `name`, and `roles` — through `PATCH /v1/workers/{id}`; it changes server-stored values and does not create a new credential or Agent identity. Each command supports `--json`.

The Workers page identifies and filters pending Workers and offers Approve and Revoke. The Web Settings **Security & Trust** group edits the `requireWorkerApproval` policy. The Workers page and Security & Trust settings are Admin-only; the Web UI cannot be used with Worker-tier or Owner-tier credentials. The CLI mirrors the policy as `myrlet policy show` and `myrlet policy set [--auto-approve <bool>]`; an omitted flag leaves the policy unchanged. The approval semantics live in [Authorization — Worker trust and approval](authorization.md#worker-trust-and-approval).

### Capability list commands

`myrlet capabilities list` is available to any authenticated tier. `myrlet capabilities add <name> --description <text>` and `myrlet capabilities remove <name>` require Admin and map to the [Capability list](authorization.md#capability-list) routes. Each command supports `--json`.

### Prompt, skill, and binding commands

`myrlet prompts list/read` and `myrlet skills list/read` are Owner/Admin reads. `myrlet prompts put <name> --file <path>`, `myrlet skills put <name> <directory>`, and `myrlet bindings set <scope> [--prompt <name>]... [--skill <name>]...` require Admin. `myrlet bindings show <scope>` is an Owner/Admin read. The CLI collects a skill directory from regular UTF-8 files only, rejects symlinks, and sends the whole replacement atomically. The catalog, scope, and snapshot rules are owned by [Prompt and Skill Context](context.md).

### Execution-local CLI commands

`context show <task-id>`, `context prompts read <task-id> [name]`, `context skills read <task-id> <name> [path]`, `progress sync <task-id>`, `done <task-id>`, `result check <task-id>`, `result sync <task-id>`, and `result status <task-id>` take no Hub credential. They write one JSON request to `worker/control.sock` under `MYRLET_HOME` and read one `LocalReply` (see [Worker protocol — Worker local state, control socket, and shutdown](worker-protocol.md#worker-local-state-control-socket-and-shutdown)). The context commands return the bounded index or paged effective prompt/skill content captured by the committed claim, never current Hub catalog values. They work while the Hub is unreachable and after a restart; a partial page names its concrete, shell-safe `--cursor` continuation, preserving the selected skill path. [Progress sync](worker-protocol.md#progress-sync) validates the complete local report and requests reconciliation. Each reply separates **local receipt** (the Worker received and acted on the command) from **Hub confirmation** (the Hub stored the resulting value); `result status` reports `equal`, `different`, `missing_locally`, `missing_remotely`, `absent`, or `unknown` (Hub unreachable) and never writes. A Task ID the Worker never registered is rejected locally, so a stale command cannot act on a newer Task reusing the same Slot.

### Desktop Shell (next iteration)

Planned, not shipped in V1:

- **Desktop shell** — an optional Tauri 2 wrapper in a later iteration, hosting the same embedded Web UI as a native window without forking the web surface. As a human UI client, it requires Admin.
- **Owner Agent (optional, BYOK)** — a future graphical Client MAY offer an optional BYOK Owner Agent (e.g., via Pi SDK) running strictly at the Client boundary through ordinary Hub APIs; it MUST NEVER become a Hub, Worker, CLI, or core Client dependency. If the Owner Agent runs inside a Worker, it uses that Worker's identity and tier.
- **Out of scope** — graph editing and workflow builders, saved view managers, and static login diagrams.
