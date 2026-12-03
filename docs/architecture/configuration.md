# Configuration and Fixed Constants

This is the single home for Myrlet's configuration shape and for every fixed numeric bound. Other architecture documents reference these values by link instead of restating them.

## `hub.yaml`

Hub configuration is YAML at `$MYRLET_HOME/hub/hub.yaml` and accepts only `bindAddr`, `uiEnabled`, and `shutdownTimeoutMs`. The Hub installation ID `hubId` lives in the SQLite `hub_settings` row, not in a separate file.

## `worker.yaml`

`$MYRLET_HOME/worker/worker.yaml` describes the Worker's Hub connection and its scheduling inventory at the Worker level; it is YAML only and is validated by `worker check-config` before use. Unknown keys are rejected. It is the sole source of these settings; environment variables never override it.

- `hub` — the Hub base URL the Worker connects to.
- `hubCaFile` — optional extra CA bundle for mandatory `wss://` TLS verification.
- `shutdownTimeoutMs` — optional drain bound on `SIGTERM` / `SIGINT` (default 30 s).
- `slots` — Slot count, `0..=256` (default `0`, so a Worker with no Slots never claims). The Worker derives the Slot IDs `slot-1` … `slot-N`; `slotId` stays on the wire and on the Task.
- `capabilities` — a list of Worker-level capability names, chosen from the Hub's [Capability list](authorization.md#capability-list); at most 16 per Worker. Myrlet never installs or probes them.
- `executors` — ordered adapters, each a `kind` (`claude`, `codex`, `pi`, or `process`) plus an optional local `path` (default: resolve the kind's binary from `PATH`). Only `process` takes `args`. The first Executor is the default; each kind appears at most once. There is no Executor `id` and no Executor timeout: the only execution timeout is the Task's `execution.timeoutSeconds`. At least one Executor is required when `slots > 0`.

The Worker identity `workerId` is not configured in YAML: it is Hub-assigned at pairing and stored in `worker/credentials.json` (see [Worker protocol](worker-protocol.md#worker-topology-enrollment-and-inventory)). The Worker display `name` and its `roles` are Hub-stored Worker attributes set by Admin, not `worker.yaml` fields (see [Storage](storage.md) and [Authorization — Worker trust and approval](authorization.md#worker-trust-and-approval)). `hub`, `hubCaFile`, `shutdownTimeoutMs`, and Executor `path` / `args` stay local and are never reported.

Example:

```yaml
hub: https://myrlet.example.com
hubCaFile: /etc/myrlet/ca.pem
shutdownTimeoutMs: 30000
slots: 4
capabilities: [docker, homelab-net]
executors:
  - kind: claude
    path: /usr/local/bin/claude
  - kind: codex
  - kind: process
    path: /bin/sh
    args: ["-c", "..."]
```

## Environment Variables

Hub and Worker configuration lives only in YAML; environment variables never override `hub.yaml` or `worker.yaml`.

| Variable | Used by | Meaning |
| --- | --- | --- |
| `MYRLET_HOME` | Hub, Worker, CLI | Absolute data root on a local filesystem, outside any Git checkout. |
| `MYRLET_ADMIN_TOKEN` | Hub, CLI | Admin principal bearer token. |
| `MYRLET_HUB_URL` | CLI | Hub base URL; the CLI has no YAML (default `http://127.0.0.1:4140`). Set from the Worker's live `hub` for launched Harnesses. |
| `MYRLET_HUB_CA_FILE` | CLI | Optional additional PEM trust roots; set from the Worker's live `hubCaFile` for launched Harnesses, unset when none is configured. TLS verification remains enabled. |

## Fixed Constants

These bounds are fixed and are not configurable.

| Constant | Value | Meaning |
| --- | --- | --- |
| Task Tree depth | 5 levels including the Root (`depth` 1..=5) | Maximum hierarchy depth. |
| Workspace id | ASCII token, ≤ 64 chars | Stable identifier: ASCII alphanumerics and `.`, `_`, `:`, `+`, `-`; `.` and `..` are rejected; default `general`. |
| Workspace name | 128 chars | Nonblank display name. |
| Prompt/skill name | ASCII token, ≤ 64 chars | Hub catalog name: ASCII alphanumerics and `.`, `_`, `:`, `+`, `-`; `.` and `..` are rejected. |
| Prompt text | 1 MiB UTF-8 | Current catalog prompt bound; the complete claim snapshot bound below is authoritative. |
| Claim context snapshot | 1 MiB serialized JSON | Complete resolved prompts, sources, skill metadata, paths, and file contents measured before the first claim commits. |
| Local context page | 64 KiB UTF-8 | Maximum raw text bytes returned by one `context prompts read` or `context skills read` page, ending on a UTF-8 boundary; reduced further when needed to keep the serialized reply within the local reply bound. |
| Local context index | 512 prompts / 512 skills | Fixed per-list entry bound; reduced further to fit the local reply bound, and reports `truncated` when either bound clips it. |
| Local reply | 256 KiB serialized JSON | Maximum complete `LocalReply` line, including operation envelope, JSON escaping, the context index, or one context page. |
| Startup prompt argv | 112 KiB UTF-8 | Maximum assembled prompt passed as one Harness argument; leaves headroom below Linux `MAX_ARG_STRLEN`. |
| Capability name | `[a-z0-9][a-z0-9-]*`, ≤ 32 chars | Capability name format. |
| Capabilities per Worker | 16 | Maximum capabilities a Worker may report. |
| Task title | 256 chars | Maximum title length. |
| Task prompt | 64 KiB UTF-8 | Maximum Task prompt size. |
| Task tags | 64 tags, 64 chars each | Maximum tags and tag length. |
| Task dependencies | 64 | Maximum sibling dependencies. |
| Task external references | 32 | Maximum external references. |
| Task required capabilities | 32 | Maximum required capabilities. |
| Worker roles | 16 roles, 64 chars each | Maximum roles and role length. |
| Bundle size | 100 Tasks | Maximum Tasks in one atomic import. |
| Related-summary page | 200 summaries | One-hop related-Task page, ordered by `(createdAtMs, id)`. |
| WSS frame size | 512 KiB | Maximum size of one WSS frame. |
| Inventory payload | 256 KiB, `slots` ≤ 256 | Maximum `worker.hello` inventory; at most 256 Slots. |
| Heartbeat interval | 5 s | Fixed liveness keepalive interval. |
| Lease TTL | 15 s | Fixed connection lease. |
| Request body | 2 MiB | Maximum command request body. |
| Bundle request body | 1 MiB | Maximum Bundle import request body. |
| Request timeout | 30 s | Maximum command request duration (health, SSE, WSS excluded). |
| Concurrent requests | 128 | Maximum concurrent commands (over-limit returns `413` / `408` / `503`). |
| Event retention | 10,000 | Retained events for SSE backfill; older rows are swept periodically. |
| Pairing-code retention | 24 h | Redeemed or expired `enrollment_codes` rows are swept after this age. |
| Idempotency-key retention | 7 d | `idempotency_keys` rows older than this are swept. |
| Worker Task-directory retention | 24 h | A settled per-Task directory is pruned this long after its terminal report. |
| Snapshot page | 500 Tasks | Maximum Task summaries in one Snapshot. |
| Progress size | 64 KiB file / 16 KiB compact report | Worker bounds the raw `progress.json` and the compact UTF-8 encoding of its known fields (ordered steps and nullable Task estimate). The HTTP request body has its own bound above. |
| Result text size | 64 KiB | Maximum `result.md` text. |
| SSE revalidation tick | 60 s | Periodic fallback revalidation of a Worker stream. |

## Overridable Defaults

These values are defaults that an operator may override; every other bound is fixed.

| Setting | Default | Override | Meaning |
| --- | --- | --- | --- |
| Hub bind address | `127.0.0.1:4140` | `bindAddr` in `hub.yaml` | Address the Hub listens on. |
| UI enabled | `true` | `uiEnabled` in `hub.yaml` | Serve the embedded Web UI. |
| Hub shutdown timeout | 30 s | `shutdownTimeoutMs` in `hub.yaml` | In-flight drain on `SIGTERM` / `SIGINT`. |
| Worker shutdown timeout | 30 s | `shutdownTimeoutMs` in `worker.yaml` | Drain of active work on `SIGTERM` / `SIGINT`. |
| Worker Hub URL | required | `hub` in `worker.yaml` | Hub base URL the Worker connects to. |
| Worker Hub CA bundle | Mozilla roots only | `hubCaFile` in `worker.yaml` | Extra trust anchors added to the Mozilla roots for mandatory `wss://` TLS verification. |
