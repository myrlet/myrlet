# Platform: Crates, Binaries, and Clients

This document owns the Cargo workspace layout, crate boundaries, shipped binaries and images, and the client surfaces. Authorization semantics are owned by [Authorization](authorization.md); exact CLI syntax is owned by the [CLI reference](../../skills/myrlet/references/cli.md); on-disk state and configuration are owned by [Storage, configuration, and runtime state](storage.md).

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
- `myrlet-protocol` also hosts native-only protocol helpers (filesystem and path-safety checks) that are not usable on a browser target. Because `0.1.0` is native-only, that does not constrain the shipped crates; a browser target would be a future contract change.
- Keep modules cohesive and cleanly decoupled (target **<= 300–400 LOC** per production `.rs` file; split distinct domain responsibilities instead of building monolithic files).
- Production builds MUST NOT bundle test fixtures, demo datasets, or developer component galleries.

## Binaries and Images

Binary names (`hub`, `worker`, `myrlet`) map 1:1 to the [`Dockerfile`](../../Dockerfile) build targets, so a release never ships a container whose entrypoint disagrees with its package. Three images are published from those targets:

| Image | Contents |
| --- | --- |
| `ghcr.io/myrlet/hub` | Hub plus the built-in Web UI, and `myrlet` for in-container administration. |
| `ghcr.io/myrlet/worker` | Worker only, plus `myrlet` for Harnesses running inside the container. |
| `ghcr.io/myrlet/myrlet` | All-in-one local/homelab image: Hub, built-in Web UI, and an auto-paired local Worker. |

## Embedded Web UI

`apps/web` (React/TypeScript/Vite) builds to `apps/web/dist`, which the `hub` build script embeds into the `hub` binary at compile time (no runtime filesystem dependency). The same-origin Web UI is **enabled by default**; disable it with `uiEnabled: false` in `hub/hub.yaml` (see [Storage — `hub.yaml`](storage.md#hubyaml)). A build without `apps/web/dist` still compiles and serves API-only (UI paths return the JSON `404 NotFound`). The visual and interaction system is owned by [UI Design System](../design/ui-system.md).

## Client Surfaces

All clients are thin presentation/automation shells over the Hub HTTP/SSE API; none owns a second Task state machine or scheduler. The Hub evaluates the credential's actual permission tier for every operation.

Release `0.1.0` ships the three pure-Rust binaries above, the same-origin Web UI compiled into `hub`, and one Agent Skill.

| Surface | Binary / Crate | Scope |
| --- | --- | --- |
| **CLI** | `myrlet` (`apps/cli`) | Supports all three tiers; Hub enforces each operation. Exact syntax and per-command credentials: [CLI reference](../../skills/myrlet/references/cli.md). |
| **Shared Client SDK** | `myrlet-client` (`crates/client`) | One `Client` over the native `reqwest`/Tokio transport using canonical `myrlet-protocol` DTOs. A programmatic client may authenticate with a `worker`, `owner`, or `admin` credential. There is no browser transport and `wasm32-unknown-unknown` is not a supported target. Worker-originated claim and report writes carry the live WSS connection token and belong to the Worker daemon, not the SDK. |
| **Web UI** | `apps/web` → embedded in `hub` | React/TypeScript/Vite app served same-origin: zero CORS, strict CSP, the shared Web Admin Token is submitted at login and carried in a persistent HttpOnly cookie. All Web UI access requires Admin. Scope: Hub connection, read-only Canvas and List, Task Detail (hierarchy, dependencies and blockers, claim, latest Progress, Result and Deliverable Summary, Artifacts and Links, the Activity timeline, the run record, raw archive download), a read-only Prompts browser, Worker/pairing management, the Capability list, Security & Trust policy, and Admin device approval. |
| **Agent Skill** | [skills/myrlet/SKILL.md](../../skills/myrlet/SKILL.md) | Concise CLI operating instructions for external Agents and Harnesses. An Agent uses its Worker's credential and inherits the Worker's `worker` or `owner` tier; there is no separate Agent credential. |

### Execution-local CLI commands

`context show <task-id>`, `context prompts read <task-id> [name]`, `context skills read <task-id> <name> [path]`, `progress sync <task-id>`, `done <task-id>`, `result check <task-id>`, `result sync <task-id>`, `result status <task-id>`, `deliverable artifact add <task-id> <path>`, `deliverable artifact remove <task-id> <artifact-id>`, `deliverable link add <task-id> <url> [--title <title>]`, and `deliverable link remove <task-id> <link-id>` take no Hub credential. They write one JSON request to `worker/control.sock` under `MYRLET_HOME` and read one `LocalReply` (see [Worker protocol — Worker local state, control socket, and shutdown](worker-protocol.md#worker-local-state-control-socket-and-shutdown)). The context commands return the bounded index or paged effective prompt/skill content captured by the committed claim, never current Hub catalog values. They work while the Hub is unreachable and after a restart. The Deliverable commands are owned by [Deliverables](deliverables.md). Exact flags and reply semantics are owned by the [CLI reference](../../skills/myrlet/references/cli.md#execution-local-commands).

### Desktop Shell (next iteration)

Planned, not shipped in `0.1.0`:

- **Desktop shell** — an optional Tauri 2 wrapper in a later iteration, hosting the same embedded Web UI as a native window without forking the web surface. As a human UI client, it requires Admin.
- **Owner Agent (optional, BYOK)** — a future graphical Client MAY offer an optional BYOK Owner Agent (e.g., via Pi SDK) running strictly at the Client boundary through ordinary Hub APIs; it MUST NEVER become a Hub, Worker, CLI, or core Client dependency. If the Owner Agent runs inside a Worker, it uses that Worker's identity and tier.
- **Out of scope** — graph editing and workflow builders, saved view managers, and static login diagrams.
