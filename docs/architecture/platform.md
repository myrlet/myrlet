# Platform: Crates, Binaries, and Clients

This document owns the Cargo workspace layout, crate boundaries, shipped binaries and images, and the client surfaces. Authorization semantics are owned by [Authorization](authorization.md); exact CLI syntax is owned by the [CLI reference](../../skills/myrlet/references/cli.md); on-disk state and configuration are owned by [Storage, configuration, and runtime state](storage.md).

## Cargo Workspace Layout and Crate Boundaries

Myrlet uses single-word directory names under `crates/` and `apps/`, shipping three binaries over four shared crates with strict one-way dependencies (zero duplicated domain vs. wire structs):

```text
crates/protocol (protocol: canonical Task, IDs, enums, HTTP/WSS DTOs & path safety)
   ▲
   ├── crates/store  (store: Hub SQLite persistence & append-only event log)
   ├── crates/worker (execution: Worker per-Task local records, Progress watch, thin Harness adapters, Activity/run parsers, and shared Worker configuration, credential persistence, pairing, and TLS helpers)
   └── crates/client (client: transport-neutral HTTP/SSE operation layer + native reqwest/Tokio transport)
         ▲
         └── apps/
             ├── apps/hub    (pkg: hub,    bin: hub)
             ├── apps/worker (pkg: worker, bin: worker) — the daemon entrypoint over `execution`
             └── apps/cli    (pkg: myrlet, bin: myrlet) — depends on both `client` and `execution`
```

- No library crate depends on an app crate. `apps/cli` and `crates/client` MUST NOT depend on any GUI framework.
- `execution` owns shared Worker configuration, credential persistence/pairing, and TLS helpers because `apps/cli` and `apps/worker` both need them; `apps/worker` is the daemon startup binary over that crate.
- `protocol` also hosts native-only protocol helpers (filesystem and path-safety checks) that are not usable on a browser target. Because `0.1.0` is native-only, that does not constrain the shipped crates; a browser target would be a future contract change.
- Production builds MUST NOT bundle test fixtures, demo datasets, or developer component galleries.

## Binaries and Images

Binary names (`hub`, `worker`, `myrlet`) map 1:1 to the [`Dockerfile`](../../Dockerfile) build targets, so a release never ships a container whose entrypoint disagrees with its package. Three images are published from those targets:

| Image | Contents |
| --- | --- |
| `ghcr.io/myrlet/hub` | Hub plus the built-in Web UI, and `myrlet` for in-container administration. |
| `ghcr.io/myrlet/worker` | Worker only, plus `myrlet` for Harnesses running inside the container. |
| `ghcr.io/myrlet/myrlet` | All-in-one local/homelab image: Hub, built-in Web UI, and an auto-paired local Worker. |

## Embedded Web UI

`apps/web` (React/TypeScript/Vite) builds to `apps/web/dist`, which the `hub` build script embeds into the `hub` binary at compile time (no runtime filesystem dependency). UI serving, the `uiEnabled` toggle, and the API-only fallback are owned by [Hub API — Embedded Web UI](hub-api.md#embedded-web-ui-admin-only). The visual and interaction system is owned by [UI Design System](../../DESIGN.md#web-ui-design-system).

## Client Surfaces

All clients are thin presentation/automation shells over the Hub HTTP/SSE API; none owns a second Task state machine or scheduler. The Hub evaluates the credential's actual permission tier for every operation.

Release `0.1.0` ships the three pure-Rust binaries above, the same-origin Web UI compiled into `hub`, and one Agent Skill.

| Surface | Binary / Crate | Scope |
| --- | --- | --- |
| **CLI** | `myrlet` (`apps/cli`) | Primary CLI-first coordination, Worker-local setup, execution-local reporting, and administration surface across all three tiers; Hub enforces each Hub operation. `apps/cli` exposes Worker configuration validation, pairing, and credential import over the shared helpers in `execution`; `apps/worker` is the daemon startup binary. Exact syntax and per-command credentials: [CLI reference](../../skills/myrlet/references/cli.md). |
| **Shared Client SDK** | `client` (`crates/client`) | One `Client` over the native `reqwest`/Tokio transport using canonical `protocol` DTOs. A programmatic client may authenticate with a `worker`, `owner`, or `admin` credential. There is no browser transport and `wasm32-unknown-unknown` is not a supported target. Worker-originated claim and report writes carry the live WSS connection token and belong to the Worker daemon, not the SDK. |
| **Web UI** | `apps/web` → embedded in `hub` | React/TypeScript/Vite app served same-origin: zero CORS, strict CSP, the shared Web login credential (random token or chosen passphrase) is submitted at the native login form, which issues a separate opaque browser session carried in a persistent HttpOnly cookie. All Web UI access requires Admin. Scope: Hub connection, read-only Task monitor (Canvas, List, and Task Detail inspector: hierarchy, dependencies and blockers, claim, latest Progress, Result and Deliverable Summary, Artifacts and Links, the Activity timeline, the run record, and raw archive download), a Prompts view that creates, edits, and deletes the one Prompt of each scope while labeling the Hub text as the Myrlet default or customized and showing UI-only help for empty Space/Worker scopes, Worker/pairing management, the Capability list, Security & Trust policy, and Admin device approval. Task submission, lifecycle mutations, and live Harness controls belong to the CLI, not the Web UI. |
| **Agent Skill** | [skills/myrlet/SKILL.md](../../skills/myrlet/SKILL.md) | Concise CLI operating instructions for external Owner Agents and execution Harnesses. An Agent runs under the Worker's OS identity and inherits the Worker's `worker` or `owner` tier; there is no separate Agent credential and none is injected into its environment. Execution-local commands take no Hub credential, while commands that use the Hub authenticate with the Worker credential the Worker holds; see [Authorization — Non-Invasive Harness Boundary](authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox). |

### Execution-local CLI commands

`context`, `progress`, `result`, `attach`, `detach`, `link`, `unlink`, and `done` take no Hub credential. They write one JSON request to `worker/control.sock` under `MYRLET_HOME` and read one `LocalReply` (see [Worker protocol — Worker local state, control socket, and shutdown](worker-protocol.md#worker-local-state-control-socket-and-shutdown)). Commands that do use the Hub (`list`, `show`, `submit`, and similar) authenticate with the Worker credential the Worker holds; the execution-local commands above never require one. `context <task-id>` returns the complete Context captured by the committed claim in one call, never current Hub values, and works while the Hub is unreachable and after a restart. Its format and bounds are owned by [Scoped Prompts and Context](context.md#context); the Deliverable commands by [Deliverables](deliverables.md). Exact flags and reply semantics are owned by the [CLI reference](../../skills/myrlet/references/cli.md#execution).

### Desktop Shell (next iteration)

Planned, not shipped in `0.1.0`:

- **Desktop shell** — an optional Tauri 2 wrapper in a later iteration, hosting the same embedded Web UI as a native window without forking the web surface. As a human UI client, it requires Admin.
- **Owner Agent (optional, BYOK)** — a future Web or Desktop client MAY offer an optional client-boundary BYOK Owner Agent (for example via Pi SDK, supporting mobile or hosts without a local Harness) that holds the user's conversation and drives the Hub strictly through ordinary `myrlet` CLI / Client operations while keeping Task views a read-only monitor; it MUST NEVER become a Hub, Worker, CLI, or core Client dependency. If the Owner Agent runs inside a Worker, it uses that Worker's identity and tier.
- **Out of scope** — graph editing and workflow builders, saved view managers, and static login diagrams.
