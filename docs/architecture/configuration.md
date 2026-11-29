# Configuration and Fixed Constants

This is the single home for Myrlet's configuration shape and for every fixed numeric bound. Other architecture documents reference these values by link instead of restating them.

## `hub.yaml`

Hub configuration is YAML at `$MYRLET_HOME/hub/hub.yaml` and accepts only `bindAddr`, `uiEnabled`, and `shutdownTimeoutMs`. The Hub installation ID `hubId` lives in the SQLite `hub_settings` row, not in a separate file.

## `worker.yaml`

`$MYRLET_HOME/worker/worker.yaml` describes the Worker's Slots, capabilities, and Executors; it is YAML only and is validated by `worker check-config` before use. It carries only inventory-relevant facts, so Hub connectivity can be overridden by `MYRLET_HUB_URL`.

- `hubUrl` — the Hub base URL the Worker connects to (overridable by `MYRLET_HUB_URL`).
- `slots` — each Slot names a `slotId`, optional `roles`, `capabilities` (`name` + `state`, where state is the closed enum `available | degraded | unavailable`), `executors`, `enabled` (default `true`; a disabled Slot is never offered work), and `advisoryCapacity` (optional, `null` = unknown, never `0`).
- `executors` — an operator-configured adapter selected by the `kind` tag (`claude`, `codex`, `pi`, or `process`) plus an `id`, and reported to the Hub in inventory as an Executor ID and kind. Commands, arguments, timeouts, credentials, and the Hub URL stay local and are never part of the reviewable configuration.

Example:

```yaml
hubUrl: http://127.0.0.1:4140
slots:
  - slotId: mac-default
    roles: [coding, build]
    capabilities:
      - name: rust
        state: available
    executors:
      - kind: claude
        id: claude-code
      - kind: codex
        id: codex-cli
      - kind: pi
        id: pi-cli
```

## Environment Variables

These variables keep their behavior and are not extended.

| Variable | Used by | Meaning |
| --- | --- | --- |
| `MYRLET_HOME` | Hub, Worker, CLI | Absolute data root on a local filesystem, outside any Git checkout. |
| `MYRLET_ADMIN_TOKEN` | Hub, CLI | Admin principal bearer token. |
| `MYRLET_HUB_BIND` | Hub | Hub bind address (default `127.0.0.1:4140`). |
| `MYRLET_HUB_UI` | Hub | Set `false` to disable the embedded Web UI (default enabled). |
| `MYRLET_HUB_SHUTDOWN_TIMEOUT_MS` | Hub | Drain bound on shutdown (overridable default below). |
| `MYRLET_HUB_URL` | Worker, CLI | Hub base URL for the CLI and Worker (default `http://127.0.0.1:4140`). |
| `MYRLET_HUB_CA_FILE` | Worker | Operator-supplied CA bundle for mandatory `wss://` TLS verification. |
| `MYRLET_WORKER_SHUTDOWN_TIMEOUT_MS` | Worker | Drain bound on shutdown (overridable default below). |

## Fixed Constants

These bounds are fixed and are not configurable.

| Constant | Value | Meaning |
| --- | --- | --- |
| Task Tree depth | 5 levels including the Root (`depth` 1..=5) | Maximum hierarchy depth. |
| Task category | 64 chars (default `"general"`) | Free ASCII token, retrieval/filter only. |
| Bundle size | 100 Tasks | Maximum Tasks in one atomic import. |
| Related-summary page | 200 summaries | One-hop related-Task page, ordered by `(createdAtMs, id)`. |
| WSS frame size | 512 KiB | Maximum size of one WSS frame. |
| Inventory payload | 256 KiB and 256 Slots | Maximum `worker.hello` inventory. |
| Heartbeat interval | 5 s | Fixed liveness keepalive interval. |
| Lease TTL | 15 s | Fixed connection lease. |
| Request body | 2 MiB | Maximum command request body. |
| Bundle request body | 1 MiB | Maximum Bundle import request body. |
| Request timeout | 30 s | Maximum command request duration (health, SSE, WSS excluded). |
| Concurrent requests | 128 | Maximum concurrent commands (over-limit returns `413` / `408` / `503`). |
| Event retention | 10,000 | Retained events for SSE backfill. |
| Snapshot page | 500 Tasks | Maximum Task summaries in one Snapshot. |
| Progress file size | 64 KiB file / 16 KiB text | Maximum `progress.json` and its `text`. |
| Result text size | 64 KiB | Maximum `result.md` text. |
| SSE revalidation tick | 60 s | Periodic fallback revalidation of a Worker stream. |

## Overridable Defaults

These values are defaults that an operator may override; every other bound is fixed.

| Setting | Default | Override | Meaning |
| --- | --- | --- | --- |
| Hub bind address | `127.0.0.1:4140` | `bindAddr` in `hub.yaml`, `MYRLET_HUB_BIND` | Address the Hub listens on. |
| UI enabled | `true` | `uiEnabled` in `hub.yaml`, `MYRLET_HUB_UI` | Serve the embedded Web UI. |
| Hub shutdown timeout | 30 s | `shutdownTimeoutMs` in `hub.yaml`, `MYRLET_HUB_SHUTDOWN_TIMEOUT_MS` | In-flight drain on `SIGTERM` / `SIGINT`. |
| Worker shutdown timeout | 30 s | `MYRLET_WORKER_SHUTDOWN_TIMEOUT_MS` | Drain of active work on `SIGTERM` / `SIGINT`. |
| Hub URL | `http://127.0.0.1:4140` | `MYRLET_HUB_URL` (and `hubUrl` in `worker.yaml`) | Hub base URL for the CLI and Worker. |
