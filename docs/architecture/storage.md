# Storage, Configuration, and Runtime State

Myrlet's canonical on-disk state lives under one `MYRLET_HOME` data root. Hub and Worker processes are configured by YAML files in that root; the CLI's Admin credential is also stored at the root. Harness binaries, Harness configs, Provider Credentials, Sessions, and Workspaces stay outside `MYRLET_HOME`.

This document owns the data-root layout, locks, SQLite tables, `hub.yaml`, `worker.yaml`, environment variables, and every fixed numeric bound. Other documents reference these values by link instead of restating them.

## Data Root (`MYRLET_HOME`)

`MYRLET_HOME` is the single local data root for Myrlet-owned state. Set an explicit absolute path on a local filesystem, outside any Git checkout (e.g., `/var/lib/myrlet` or `$HOME/.local/share/myrlet`). Hub and Worker are separate OS processes; they may share one `MYRLET_HOME` on the same Host or run on different Hosts without a shared filesystem. One `MYRLET_HOME` represents one Hub/Worker context; use a separate data root when operating against a different Hub. V1 does not provide multi-Hub credential profiles.

```text
MYRLET_HOME/
├── credentials.json       # Admin CLI credential (0600; trusted operator only)
├── hub/
│   ├── hub.yaml             # optional Hub configuration (bindAddr, uiEnabled, shutdownTimeoutMs)
│   ├── hub.lock             # exclusive single-instance lock (0600)
│   ├── admin.sock           # Hub-local Admin control socket (0600)
│   ├── hub.sqlite           # single SQLite database (0600, holds hubId)
│   └── artifacts/<taskId>/  # confirmed Artifact files, keyed by opaque artifactId
└── worker/
    ├── worker.yaml          # Worker-level Hub connection, Slots, capabilities, Executors
    ├── credentials.json     # Hub-issued Worker credential binding (0600)
    ├── worker.lock          # exclusive single-instance lock (0600)
    ├── control.sock         # local CLI control channel (0600)
    ├── metrics-spool.json   # persistent metric sequence and pending samples (0600)
    └── tasks/<taskId>/      # 0700, created by the Worker
        ├── task.json        # Worker-private record
        ├── progress.json    # Harness-written
        ├── result.md        # Harness-written
        ├── events.jsonl     # Harness stdout (structured output)
        ├── stderr.log       # Harness stderr
        └── artifacts/       # pending Artifact staging copies, keyed by artifactId
```

Hub Artifact directories and Worker staging directories are created with mode `0700`; confirmed Hub files and staged Worker files use mode `0600`. The Hub stores only confirmed Artifact bytes at `hub/artifacts/<taskId>/<artifactId>`. Receiving bytes use a temporary file in the same Task directory and are atomically renamed to the final Artifact ID only after length and SHA-256 verification; temporary files are never exposed for download.

- Harness binaries, Harness configs, Provider Credentials, Sessions, and Workspaces live **outside** `MYRLET_HOME` and are owned by the Harness/operator. The Myrlet Worker identity remains in `worker/credentials.json`.
- Default logs write to `stdout`/`stderr` for external supervisors (`systemd`, `launchd`, Docker).
- Hub configuration is YAML at `hub/hub.yaml` and accepts only `bindAddr`, `uiEnabled`, and `shutdownTimeoutMs`; every other bound is a fixed constant. Configuration lives only in YAML; environment variables never override it. See [`hub.yaml`](#hubyaml).
- The Hub installation ID `hubId` lives in the SQLite `hub_settings` row, not in a separate file.

## Single-Instance Locks

- `hub/hub.lock` and `worker/worker.lock` (`0600`) are exclusive, non-blocking OS file locks held for the process lifetime and released by the kernel on any exit, so no stale-lock cleanup is needed.
- `hub`, `worker`, and `worker pair` take their lock before touching any state and exit non-zero naming the holder's PID if it is taken. `worker check-config` and `myrlet` do not lock.
- `worker/control.sock` is unlinked and bound only after `worker/worker.lock` is held.
- `hub/admin.sock` is a Unix domain socket owned by the Hub service identity, created with mode `0600` only after `hub/hub.lock` is held. The Hub rejects a symlink or non-socket at that path, unlinks a stale socket only after acquiring the lock, and removes the socket on clean shutdown. It is distinct from the Worker control socket; the Hub verifies the connecting peer's OS identity and accepts Local Root only from the OS administrator identity (UID 0 on supported Unix-like hosts). It is never exposed over TCP.
- `MYRLET_HOME` must be on a local filesystem.

The security aspect of these locks (fail-closed instead of sharing or corrupting state) is stated in [Security — Transport and filesystem safety](authorization.md#transport-and-filesystem-safety).

## Hub SQLite Concurrency Model

- Hub uses **one local SQLite database** in WAL mode (`PRAGMA foreign_keys = ON`, bounded `busy_timeout`).
- Synchronous `rusqlite` work MUST NOT block Tokio async scheduler threads: wrap the single writer connection behind a one-permit semaphore + `tokio::task::block_in_place` on the multi-thread Tokio runtime (running inline only on current-thread test runtimes). Do not introduce separate actor threads, connection pools, or external message brokers.

### Tables

| Table | Holds |
| --- | --- |
| `spaces` | Logical Space catalog (`id`, `name`, `created_at_ms`, `updated_at_ms`). The `general` row always exists. Owned by [Spaces](spaces.md). |
| `prompts` | At most one Markdown Prompt per scope (`id`, `text`, `created_at_ms`, `updated_at_ms`), where `id` is `hub`, `space:<spaceId>`, or `worker:<workerId>`. An absent row means the scope has no Prompt. Owned by [Scoped Prompts and Context](context.md). |
| `tasks` | Task definition and relationship fields (the stored `definition_json` carries every client-supplied field, including the draft-only `repeat` setting), the referenced `space_id`, status (`draft`, `held`, `queued`, `dispatched`, `finished`, or `cancelled`), owner, claim fields (`claimed_worker_id`, `slot_id`, `executor_kind`, `claimed_at_ms`, `claimed_context_json`, `cancel_state`, `cancel_reason`), Deliverable Summary and Result (`deliverable_summary`, `deliverable_result_markdown`, `deliverable_result_sha256`, `deliverable_result_observed_at_ms`, `deliverable_result_recorded_at_ms`), Activity count and run record (`run_executor_kind`, `run_model`, `run_session_id`, `run_started_at_ms`, `run_ended_at_ms`, `run_end_outcome`, the five token-usage columns), lifecycle stamps (`terminal_at_ms`, `archived_at_ms`), and timestamps. `claimed_context_json` is the complete immutable first-claim snapshot (`{ spaceId, workerId, hubPrompt, spacePrompt, workerPrompt }`) and is never read by Task/Snapshot projections. The Task row is the one-to-one Deliverable owner; no separate `task_deliverables` table or Deliverable ID exists. No `version`. |
| `task_deps` | Sibling dependency edges. |
| `task_progress` | One latest Progress row per Task (Task ID, the normalized step document, Worker observation stamp, latest and first Hub receipt times). There is no whole-Task estimate. |
| `task_activity` | One row per `(task_id, seq)` holding the [canonical Activity item](hub-api.md#activity-item). The single writer replaces the stored projection on upsert. |
| `task_archives` | One compressed Harness stdout archive per Task (`task_id`, `compression`, `data`, `received_bytes`, `raw_length`, `raw_sha256`, receiving/confirmed timestamps). `data` is a capacity buffer written through SQLite incremental BLOB I/O; `received_bytes` is the acknowledged contiguous prefix. A row exists while chunks are received and after verification; the Hub never deletes it through Task retention. |
| `task_artifacts` | Artifact metadata and upload checkpoint (`task_id`, `artifact_id`, original `name`, optional `media_type`, declared `size_bytes`, `sha256`, acknowledged `received_bytes`, registration `created_at_ms` for upload retention, and nullable `confirmed_at_ms`). Unconfirmed rows are not exposed in Task detail. Confirmed file bytes live under `hub/artifacts/{taskId}/{artifactId}`. |
| `task_links` | Link metadata (`task_id`, `link_id`, optional `title`, absolute HTTP(S) `url`). |
| `admin_credentials` | Independently revocable remote Admin CLI credentials (`credential_id`, SHA-256 `token_hash`, `created_at_ms`). Revocation deletes the credential row; no plaintext token is stored. Owned by [Admin credential lifecycle](authorization.md#admin-credential-lifecycle). |
| `admin_device_requests` | Short-lived one-time Device Authorization requests (`request_id`, SHA-256 `device_code_hash`, non-secret display `user_code`, `status`, `created_at_ms`, `expires_at_ms`). Status is `pending`, `approved`, `denied`, or `consumed`; successful redemption creates an `admin_credentials` row and marks the request `consumed` in the same writer transaction. The polling device code is stored only as a verifier; the user code is a non-secret identifier the approving operator matches, and is never a credential. |
| `workers` | Server-controlled `permissionTier` (`worker` or `owner`), Admin-set display `name` and `roles`, approval, revoked state, `inventory_json` (latest `worker.hello` inventory), token hash, last-seen, `created_at_ms`, and `rotated_at_ms`. |
| `worker_metric_samples` | Append-only Worker resource history: `(worker_id, sample_seq)` primary key, the observation `sampled_at_ms`, actual `interval_ms`, `scope`, nullable CPU cores, memory bytes, disk bytes/rates, and the Hub `accepted_at_ms`. Every accepted sample is its own row; the latest view is `MAX(sample_seq)` per Worker. No latest-only cache, rollup, or downsample table exists. |
| `capabilities` | Hub-maintained capability list (`name`, `description`, `created_at_ms`). |
| `hub_settings` | Singleton row with `require_worker_approval`, `hub_id`, and nullable `web_admin_token_hash` holding the **single shared Web login credential verifier**: either the lowercase hex SHA-256 of a randomly generated Web Admin Token or an encoded `pbkdf2-sha256$<iterations>$<salt>$<key>` passphrase verifier. The pre-release column name is retained so an existing token installation upgrades without a migration. Local Root is an operating-system capability and has no database credential row. |
| `web_admin_sessions` | One row per successful Web login (`session_sha256`, `created_at_ms`) storing only the SHA-256 verifier of that browser's opaque random session credential. The plaintext session exists only in the browser cookie. Rotating or clearing the shared Web login credential deletes every row in the same transaction; sessions have no application expiry. |
| `enrollment_codes` | Short-lived one-time pairing codes. |
| `hub_events` | Append-only `seq`, `kind`, `payload_json`, `created_at_ms` event log. |
| `idempotency_keys` | Replayed submit/import/coordination requests, keyed by `(op, caller, key)` so one caller cannot replay another's committed result. |

The `workers` row holds the server-controlled `permissionTier` (`worker` or `owner`), the Admin-set display `name` and `roles`, approval, and `inventory_json`, the Worker's latest reported `worker.hello` inventory. New pairing defaults to `worker`; only Admin can change the tier, `name`, or `roles`. Trust decisions, inventory reports, Admin updates, and their associated Pair or tier change are serialized by the existing SQLite writer. The `capabilities` table is owned by [Authorization — Capability list](authorization.md#capability-list). The `spaces` table and its `general` seed row are owned by [Spaces](spaces.md); the `prompts` table by [Scoped Prompts and Context](context.md). The authority rules for these facts live in [Authorization](authorization.md).

### Schema cutover

Myrlet `0.1.0` is pre-release: a schema change is applied in place and there is no migration, compatibility column, dual-read path, or data rewrite. A Hub database created before the Space and scoped-Prompt cutover is neither rewritten nor deleted; the Hub fails closed when it finds one and the operator must start from a fresh `hub.sqlite`. Initialization applies the complete DDL and seed rows in one SQLite transaction, so an incompatible existing schema fails without leaving any partially created table, index, or seed row behind. That includes the immediately previous `tasks` schema, which lacks `terminal_at_ms` / `archived_at_ms`, and a `task_archives` table whose received prefix is implicit in the BLOB length rather than the `received_bytes` column; both are rejected during initialization instead of opening and failing on the first Task read.

The cutover removed the named Prompt catalog, the Skill catalog, the ordered bindings, and the paged Context reads, and renamed the logical Workspace to Space. Operator content is never silently discarded: before upgrading, export the effective prompt, skill, and binding content with the previous CLI (`myrlet prompts read <name>`, `myrlet skills read <name>`, `myrlet bindings show <scope>`), start the new Hub from a fresh `hub.sqlite`, move each Worker's pre-cutover `worker/tasks/` aside (the Worker fails closed on old `task.json` records), and write one Prompt per scope with `myrlet update prompt:<scope> --file <path>`. A fresh database also requires re-enrolling Workers and re-creating Admin credentials; install any Skill natively in each Harness. The removal and upgrade procedure are owned by [Scoped Prompts and Context — Removed Catalog and Skills](context.md#removed-catalog-and-skills).

A restored or hand-inserted terminal Task row that lacks `terminal_at_ms` is never archived and never authorizes local cleanup: the Hub never infers a terminal time from `updated_at_ms`.

The shared Web login credential predates this cutover in the `web_admin_token_hash` column, so an existing random-token installation keeps working: initialization adds the empty `web_admin_sessions` table if absent and does not rewrite the stored verifier. Cookies issued before the upgrade carried the token itself and are rejected because they are not sessions; those browsers sign in again. `myrlet rotate password --local` may then replace the token with a passphrase in place.

### Retention

The single writer periodically sweeps retained rows to bound their growth without new tables or counters, and the same sweep advances the Task archive lifecycle:

- `hub_events` keeps the newest `EVENT_RETENTION_WINDOW` rows ([Fixed constants](#fixed-constants)). Trimming only ever removes rows a backfill cursor could no longer replay, so the `410 CursorExpired` boundary is unchanged, and the `AUTOINCREMENT` key never reuses a `seq`.
- `enrollment_codes` rows that expired or were consumed are deleted after the pairing-code retention period; a live unredeemed code is never touched.
- `admin_device_requests` rows, including denied and consumed requests, are retained through their original expiry plus the Device Authorization terminal retention period ([Fixed constants](#fixed-constants)), then swept. Expiry is derived from `expires_at_ms`; no additional expiry state or tombstone table is needed. Retained terminal rows cannot be approved or redeemed again. Admin CLI credentials remain until explicitly revoked; the shared Web login credential verifier remains in `hub_settings` and browser sessions remain in `web_admin_sessions` until the credential is rotated or cleared, or that browser logs out.
- `idempotency_keys` rows older than the idempotency retention period are deleted; no caller replays a key that old, so the same key re-applies as a fresh command rather than conflicting.
- Terminal Tasks whose `terminal_at_ms` is at least [the archive delay](#fixed-constants) old are marked with `archived_at_ms`. The stamp is written once and never moved by later sweeps, so archival is idempotent.
- Abandoned unconfirmed Artifact uploads are deleted after the fixed Artifact upload retention. Deleting an unconfirmed upload never deletes or rewrites the Task, its Activity, or its Deliverable. Confirmed Artifact rows and files do not expire.
- `worker_metric_samples` rows are deleted once their Hub `accepted_at_ms` is older than the fixed 30-day raw-history retention. Every sample inside that window is retained at full resolution: there is no downsampling, rollup, or coalescing, and the latest projection remains available until its row is swept.

The Task archive lifecycle never deletes a Task row or any Task-associated data: Task definition and history, dependencies, Progress, Activity and tool-call records, Result, the confirmed or partial Raw Harness Archive, and Deliverables / Artifacts are all retained. The global housekeeping above is independent of that lifecycle.

Retention deletes only rows that can no longer be observed or replayed; it never rewrites Task, Worker, or capability facts.

## Worker Per-Task Directory and `task.json`

The Worker uses **one lightweight local store** under `MYRLET_HOME/worker/tasks/<taskId>/task.json` — atomic per-Task JSON, loaded into an in-memory index — for task correlation, the claimed `TaskDefinition` and the first-claim Context snapshot (`claimContextSnapshot`), pending Progress/Finish/cancel/Result intent, pending Deliverable Artifact and Link operations, the outstanding Progress/Result stamps and hashes, confirmed content hashes, the Activity `events.jsonl` read offset, the last uploaded Activity `seq`, and whether the Hub confirmed the Task's compressed stdout archive. Pending Artifact bytes are staged in the same Task directory under `artifacts/{artifactId}` so restart recovery does not depend on the original source path. The Hub owns the acknowledged upload prefix; the Worker can resend staged bytes from offset zero and release the staged copy only after confirmation. There is no separate state, progress, results, or inventory directory.

The Worker creates `worker/tasks/<taskId>/` (`0700`) before launch and owns `task.json` and the private `artifacts/` staging directory. The Harness writes its own `progress.json` and `result.md`; its stdout is captured into `events.jsonl` and its stderr into `stderr.log`. The file-ownership and size rules are owned by [Harness integration — Progress and Result files](harness-integration.md#progress-and-result-files); Artifact staging and Hub storage are owned by [Deliverables](deliverables.md).

`task.json` also records the `executionRef` that identifies one submitted Harness process (boot ID, process-group ID, and group-leader start time) so restart recovery can prove or disprove process identity. See [Worker protocol — Restart recovery](worker-protocol.md#restart-recovery). The `claimContextSnapshot` object holds the immutable first-claim snapshot (`spaceId`, `workerId`, and the three optional Prompt texts); the sibling `taskDefinition` field holds the claimed definition. The local `myrlet context` command reads these two fields rather than mutable Hub state, including after a restart and while the Hub is unreachable. It also records a local `submitError` observation when the Adapter could not start the Harness, a local `terminalAtMs` stamp once handling reached its terminal report, and the Hub's authoritative `archivedAtMs` once the Worker has read it.

Resource-metric state is Worker-scoped, not Task-scoped: `worker/metrics-spool.json` (`0600`, atomic replacement) holds the persistent `nextSampleSeq`, the bounded pending sample list, and the `droppedSamples` / `rejectedSamples` counters. It is not part of any Task directory and is never pruned by the Task archive lifecycle. A corrupt spool disables metric collection instead of resetting the sequence; Task coordination is unaffected. Deleting the spool is an operator action that loses the persistent sequence: the Hub then rejects newly reused lower sequences as conflicts, so the file must be preserved across restarts.

### Worker Task-directory retention

The Worker periodically removes a `worker/tasks/<taskId>/` directory only when **all** of these hold: the Hub has marked the Task Archived and at least the fixed [Worker retention period](#fixed-constants) has elapsed since the Hub's `archivedAtMs`; the Finish (or cancel answer) is acknowledged; no Progress intent or Result revision is outstanding; no Deliverable write or Artifact upload is pending; the `artifacts/` staging directory is empty; the in-memory Activity queue is drained; and any required Harness stdout archive is confirmed by the Hub. The Worker learns `archivedAtMs` through the existing Worker-scoped Task read and persists it in `task.json`; it never starts its own archive clock and never falls back to local terminal time. A missing Hub stamp defers cleanup, including while the Worker is offline or before the Hub's archival sweep runs. A Task that is running, re-adopting a recovered process, awaiting an acknowledgement, still has anything to report, still has a staged Artifact, or still holds an unconfirmed archive is never pruned.

Cleanup removes only that per-Task runtime directory. Confirmed Deliverables / Artifacts are Hub-owned; the local `artifacts/` staging directory inside the Task directory is removed only when it is empty, so cleanup can never discard a pending upload.

## `hub.yaml`

Hub configuration is YAML at `$MYRLET_HOME/hub/hub.yaml` and accepts only `bindAddr`, `uiEnabled`, and `shutdownTimeoutMs`. The Hub installation ID `hubId` lives in the SQLite `hub_settings` row, not in a separate file.

## `worker.yaml`

`$MYRLET_HOME/worker/worker.yaml` describes the Worker's Hub connection and its scheduling inventory at the Worker level; it is YAML only and is validated by `worker check-config` before use. Unknown keys are rejected. It is the sole source of these settings; environment variables never override it.

- `hub` — the Hub base URL the Worker connects to.
- `hubCaFile` — optional extra CA bundle for mandatory `wss://` TLS verification.
- `shutdownTimeoutMs` — optional drain bound on `SIGTERM` / `SIGINT` (default 30 s).
- `slots` — Slot count, `0..=256` (default `0`, so a Worker with no Slots never claims). The Worker derives the Slot IDs `slot-1` … `slot-N`; `slotId` stays on the wire and on the Task.
- `capabilities` — a list of Worker-level capability names, chosen from the Hub's [Capability list](authorization.md#capability-list); at most 16 per Worker. Myrlet never installs or probes them.
- `executors` — ordered adapters, each a `kind` (`claude`, `codex`, `pi`, or `process`) plus an optional local `path` (default: resolve the kind's binary from `PATH`). Only `process` takes `args`. An Executor may also declare an optional `models` list of native CLI model strings, bounded to 32 entries of 128 UTF-8 bytes each (see [Fixed constants](#fixed-constants)). Only Harness Executors launch with a model; the list is operator-maintained, advisory metadata for Task submitters, and Myrlet never probes, installs, or validates against it. A missing or empty list means the Harness default. A native Harness Executor may additionally declare an optional absolute `sessionDir`: the operator-supplied root of that Harness's native Session storage, accepted and validated for [read-only Session location](harness-integration.md#native-session-location); no Task runtime path resolves it yet. It stays local to the Worker and is never reported; it is rejected for `process` and for an empty, relative, or `..`-containing path; a missing or unreadable directory never affects execution. The first Executor is the default; each kind appears at most once. There is no Executor `id` or per-Executor execution timeout; the Task's `execution.timeoutSeconds` governs handling. At least one Executor is required when `slots > 0`. A configured `path` that is empty is rejected, and within one Executor's `models` list a blank or duplicate name is rejected. `worker check-config` validates these rules locally and never resolves a binary, resolves a Session path, reads native files, or contacts the Hub.

The Worker identity `workerId` is not configured in YAML: it is Hub-assigned at pairing and stored in `worker/credentials.json` (see [Worker protocol](worker-protocol.md#worker-topology-enrollment-and-inventory)). The Worker display `name` and its `roles` are Hub-stored Worker attributes set by Admin, not `worker.yaml` fields (see [Authorization — Worker trust and approval](authorization.md#worker-trust-and-approval)). `hub`, `hubCaFile`, `shutdownTimeoutMs`, and Executor `path` / `args` stay local and are never reported; Executor kinds and their `models` lists are reported in the Worker inventory.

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
    models: [claude-sonnet-5-5, claude-opus-5-5]
    # Optional: read-only observation of this Task's native Session.
    sessionDir: /var/lib/myrlet-claude/projects
  - kind: codex
    models: [gpt-5-codex]
  - kind: process
    path: /bin/sh
    args: ["-c", "..."]
```

## Admin CLI Credential

The Admin CLI credential is stored at `$MYRLET_HOME/credentials.json` with owner-only permissions (`0600` on POSIX). It is a single-Hub record containing `hubId`, the canonical `hubOrigin` (`scheme://host[:port]`), `credentialId`, and the plaintext `token`. The Worker credential remains separate at `$MYRLET_HOME/worker/credentials.json`. This is a local credential store for the trusted operator's CLI machine; in the normal remote-admin flow, it is not the Hub/Worker service volume. Hub-local `--local` commands use the Hub's `$MYRLET_HOME` only to locate `hub/admin.sock` and do not write this Admin credential file.

On `myrlet login`, the CLI reads the target Hub's unauthenticated `GET /v1/health` response and records its `hubId` and configured origin; the one-time redemption response must report the same `hubId` before the credential is stored. Before attaching a stored Admin token to any request, the CLI requires the configured `MYRLET_HUB_URL` origin to match `hubOrigin` and performs an unauthenticated health check whose `hubId` must match the stored value. A mismatch fails locally without sending the Admin token. The CLI does not forward Admin authorization across redirects to another origin. One `MYRLET_HOME` remains one Hub/Worker context; there is no profile registry.

The CLI first tries the root-level `credentials.json`. If the file is absent, unsafe (symlink, foreign owner, or group/world-accessible mode), or unreadable by the current OS identity, the CLI falls back to `worker/credentials.json`. A readable but Hub-rejected or Hub-mismatched Admin credential fails closed rather than silently falling back. File permissions do not isolate processes running as the same OS user; in a shared-UID Hub/Worker deployment, a Harness running as that UID may read files available to it. This layout is not a sandbox; see [Authorization — Non-Invasive Harness Boundary](authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox). The Hub stores only the corresponding verifier in `admin_credentials`.

Hub Local Root is not a token or a persisted secret. It is granted only to the trusted local operating-system administrator identity through the Hub-local control path; it is not stored in `MYRLET_HOME`, SQLite, or an environment variable.

## Environment Variables

Hub and Worker configuration lives only in YAML; environment variables never override `hub.yaml` or `worker.yaml`.

| Variable | Used by | Meaning |
| --- | --- | --- |
| `MYRLET_HOME` | Hub, Worker, CLI | Absolute data root on a local filesystem, outside any Git checkout. |
| `MYRLET_ADMIN_TOKEN` | CLI only | Optional non-interactive override containing an ordinary revocable Admin CLI credential. The Hub ignores it; it never grants Local Root authority. Do not set it on a Worker service. |
| `MYRLET_HUB_URL` | CLI | Hub base URL; the CLI has no YAML (default `http://127.0.0.1:4140`). Set from the Worker's live `hub` for launched Harnesses. |
| `MYRLET_HUB_CA_FILE` | CLI | Optional additional PEM trust roots; set from the Worker's live `hubCaFile` for launched Harnesses, unset when none is configured. TLS verification remains enabled. |
| `MYRLET_WORKER_EXECUTION_BOUNDARY` | Worker | `shared` explicitly accepts a `MYRLET_HOME` that also holds Hub state; unset or empty fails closed on a detected footprint and any other value is a configuration error. This acknowledgement is not configuration and overrides no `worker.yaml` key; the rule is owned by [Authorization — Non-Invasive Harness Boundary](authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox). |

## Fixed Constants

These bounds are fixed and are not configurable.

| Constant | Value | Meaning |
| --- | --- | --- |
| Task Tree depth | 5 levels including the Root (`depth` 1..=5) | Maximum hierarchy depth. |
| Space id | ASCII token, ≤ 64 chars | Stable identifier: ASCII alphanumerics and `.`, `_`, `:`, `+`, `-`; `.` and `..` are rejected; default `general`. |
| Space name | 128 chars | Nonblank display name. |
| Prompt text | 64 KiB UTF-8 | Maximum one scoped Markdown Prompt; measured against the claim budget below. |
| Claim context snapshot | 192 KiB serialized JSON | Serialized snapshot (`hubPrompt`, `spacePrompt`, `workerPrompt`) plus serialized `TaskDefinition`, measured before the first claim commits; a larger Context returns `409 ContextSnapshotTooLarge`. |
| Local reply | 256 KiB serialized JSON | Maximum complete `LocalReply` line, including the operation envelope, JSON escaping, and the complete `myrlet context` reply. |
| Capability name | `[a-z0-9][a-z0-9-]*`, ≤ 32 chars | Capability name format. |
| Capabilities per Worker | 16 | Maximum capabilities a Worker may report. |
| Executor models | 32 models, 128 UTF-8 bytes each | Maximum advisory native model strings per configured Executor, reported in `worker.hello`. |
| Task title | 256 chars | Maximum title length. |
| Task prompt | 64 KiB UTF-8 | Maximum Task prompt size. |
| Task tags | 64 tags, 64 chars each | Maximum tags and tag length. |
| Task dependencies | 64 | Maximum sibling dependencies. |
| Task external references | 32 | Maximum external references. |
| Task required capabilities | 32 | Maximum required capabilities. |
| Task `clientRef` | 128 UTF-8 bytes | Maximum optional bundle-local Task reference. |
| Task `preferredRole` | 64 chars | Maximum optional soft Worker-role preference. |
| Task `preferredModel` | 128 UTF-8 bytes | Maximum optional pass-through Harness model string. |
| Cancel reason | 4 KiB UTF-8 | Maximum `reason` in `POST /v1/tasks/{id}/cancel`; a longer value is `400 InvalidInput`. |
| Worker roles | 16 roles, 64 chars each | Maximum roles and role length. |
| Bundle size | 100 Tasks | Maximum Tasks in one atomic import. |
| Related-summary page | 200 summaries | One-hop related-Task page, ordered by `(createdAtMs, id)`. |
| WSS frame size | 512 KiB | Maximum size of one WSS frame. |
| Inventory payload | 256 KiB, `slots` ≤ 256 | Maximum `worker.hello` inventory; at most 256 Slots. |
| Heartbeat interval | 5 s | Fixed liveness keepalive interval. |
| Lease TTL | 15 s | Fixed connection lease. |
| Cancel replay bound | 10 s | Maximum time a `worker.hello` cancellation replay may hold session admission; a stalled socket or Store failure closes the session so the next `hello` retries. |
| Request body | 2 MiB | Maximum command request body. |
| Bundle request body | 1 MiB | Maximum Bundle import request body. |
| Request timeout | 30 s | Maximum command request duration (health, SSE, WSS excluded). For archive and Artifact downloads it bounds response preparation (Store load, verification, decompression, file read), not the streamed body; a timed-out preparation keeps its download permit until the running blocking work exits. |
| Concurrent requests | 128 | Maximum concurrent commands (over-limit returns `413` / `408` / `503`). |
| Concurrent downloads | 4 | Maximum concurrent raw archive and Artifact downloads, which may each buffer the fixed 128 MiB bound; over-limit returns `503`. |
| Event retention | 10,000 | Retained events for SSE backfill; older rows are swept periodically. |
| Pairing-code retention | 24 h | Redeemed or expired `enrollment_codes` rows are swept after this age. |
| Device Authorization lifetime | 10 min | From request creation to expiry; approval does not extend it. |
| Device Authorization polling interval | 5 s | Minimum interval the CLI waits between poll requests. |
| Device Authorization creation rate | 30 requests per rolling minute per Hub | Count successful creations in the existing `admin_device_requests` table by `created_at_ms`, including denied and consumed rows; check and insert in the same writer transaction. |
| Device Authorization terminal retention | 10 min after `expires_at_ms` | Keep the existing request row and its verifiers to distinguish denied, expired, and consumed polls; sweep it after this deadline. |
| Idempotency-key retention | 7 d | `idempotency_keys` rows older than this are swept. |
| Native control bound | 10 s | Maximum Adapter-side wait for a native response while answering one `append` control request. The Worker runtime gives up on the Adapter after this bound plus a 500 ms margin (10.5 s), strictly below the control reply timeout. |
| Control reply timeout | 15 s | How long the Hub waits for the claiming Worker's `task.control_result` before answering `uncertain`. |
| Worker Task-directory retention | 72 h after `archived_at_ms` | A settled per-Task directory is pruned this long after the Hub's archive stamp, and only after required archive confirmation, no pending Deliverable writes, and no staged Artifact files. |
| Task archive delay | 24 h after `terminal_at_ms` | A terminal (`finished` or `cancelled`) Task is marked Archived by the Hub this long after its first terminal observation. |
| Task archive chunk | 512 KiB compressed | Maximum decoded compressed bytes in one archive chunk request; the fixed request-body bound still applies. |
| Task archive compressed size | 32 MiB | Maximum total compressed Harness stdout archive; a chunk that would exceed it returns `413 ArchiveTooLarge`. |
| Task archive uncompressed size | 128 MiB | Maximum decompressed Harness stdout archive, enforced by the Hub independently of the Worker-declared `rawLength`; a larger declaration returns `413 ArchiveTooLarge`. |
| Snapshot page | 500 Tasks | Maximum Task summaries in one Snapshot. |
| Progress size | 64 KiB file / 16 KiB compact report | Worker bounds the raw `progress.json` and the compact UTF-8 encoding of its known fields (the ordered step array). The HTTP request body has its own bound above. |
| Result text size | 64 KiB | Maximum `result.md` text. |
| Reasoning text | 64 KiB | Maximum `reasoning.text` bytes per Activity item, including its explicit truncation marker; the Worker truncates at a UTF-8 boundary. The raw archive keeps the exact emitted bytes. |
| Artifacts per Task | 32 | Maximum confirmed or receiving Artifact entries. |
| Links per Task | 32 | Maximum Links in one Deliverable. |
| Artifact file size | 128 MiB | Maximum size of one Artifact. |
| Artifact bytes per Task | 512 MiB | Maximum aggregate size of confirmed and receiving Artifacts. |
| Artifact upload chunk | 512 KiB | Maximum decoded bytes in one Artifact chunk; the fixed request-body bound still applies. |
| Artifact filename | 255 UTF-8 bytes | Maximum stored display filename; never used as a filesystem path. |
| Link title | 256 characters | Maximum optional display title. |
| Link URL | 2048 UTF-8 bytes | Maximum absolute HTTP(S) URL. |
| Artifact upload retention | 24 h | Abandoned unconfirmed uploads are swept after this age; confirmed Artifacts never expire. |
| Metric sample cadence | 10 s | Fixed Worker sampling interval; `intervalMs` records the actual elapsed measurement window. |
| Metric freshness budget | 30 s | A latest sample accepted within this window is `fresh`, otherwise `stale`; no sample is `neverReported`. |
| Metric raw retention | 30 d | Every accepted `worker_metric_samples` row is kept at full resolution for 30 days after `accepted_at_ms`, then swept. |
| Metric spool bound | 360 samples | Maximum unacknowledged Worker samples kept durably; a full spool drops the newest sample and increments `droppedSamples`. |
| Metric report batch | 240 samples | Maximum samples in one `POST /v1/worker/metrics` request; the Worker sends at most 60 per flush. |
| Metric history page | 200 default, 1000 max | `limit` for `GET /v1/workers/{id}/metrics/history`. |
| Metric history range | 30 d max | Maximum `fromMs`..`toMs` span; a reversed or wider range is `400 InvalidInput`. |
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
