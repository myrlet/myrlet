# Storage, Configuration, and Runtime State

Myrlet's canonical on-disk state lives under one `MYRLET_HOME` data root. Hub and Worker processes are configured by YAML files in that root; the CLI's Admin credential is also stored at the root. Harness binaries, Harness configs, Provider Credentials, Sessions, and Workspaces stay outside `MYRLET_HOME`.

This document owns the data-root layout, locks, SQLite tables, `hub.yaml`, `worker.yaml`, environment variables, and every fixed numeric bound. Other documents reference these values by link instead of restating them.

## Data Root (`MYRLET_HOME`)

`MYRLET_HOME` is the single local data root for Myrlet-owned state. Set an explicit absolute path on a local filesystem, outside any Git checkout (e.g., `/var/lib/myrlet` or `$HOME/.local/share/myrlet`). Hub and Worker are separate OS processes; they may share one `MYRLET_HOME` on the same Host or run on different Hosts without a shared filesystem. One `MYRLET_HOME` represents one Hub/Worker context; use a separate data root when operating against a different Hub. V1 does not provide multi-Hub credential profiles.

```text
MYRLET_HOME/
├── credentials.json       # per-device CLI/API credential (0600; trusted operator only)
├── hub/
│   ├── hub.yaml             # optional Hub bootstrap/config defaults (bindAddr, uiEnabled, shutdownTimeoutMs, archiveRetentionDays, webhooks, mcp)
│   ├── hub.lock             # exclusive single-instance lock (0600)
│   ├── admin.sock           # Hub-local Admin control socket (0600)
│   ├── mcp-events.key       # private dynamic callback key, excluded from backup
│   ├── hub.sqlite           # single SQLite database (0600)
│   ├── artifacts/<taskId>/  # confirmed Artifact files, keyed by opaque artifactId
│   └── archives/<taskId>.gz # verified compressed Task archives (0600)
└── worker/
    ├── worker.yaml          # Worker-level Hub connection, Slots, capabilities, Executors
    ├── credentials.json     # Hub-issued Worker credential binding (0600)
    ├── worker.lock          # exclusive single-instance lock (0600)
    ├── control.sock         # local CLI control channel (0600)
    └── tasks/<taskId>/      # 0700, created by the Worker
        ├── task.json        # versioned Worker-private record and durable lifecycle FIFO
        ├── result.md        # Harness-written Task Result (Task-wide)
        ├── events.jsonl     # Harness stdout (structured output)
        ├── stderr.log       # Harness stderr
        ├── shim.sock        # per-Task shim control socket (0600), live interactive executions only
        ├── rounds/<number>/
        │   └── progress.json  # Harness-written Progress for that Round
        └── artifacts/       # pending Artifact staging copies (.staging-<artifactId>)
```

Hub Artifact, Archive, and Worker staging directories are created with mode `0700`; confirmed Hub files and staged Worker files use mode `0600`. The Hub stores only confirmed Artifact bytes at `hub/artifacts/<taskId>/<artifactId>` and confirmed Task archives at `hub/archives/<taskId>.gz`. Incoming Artifact bytes use private `.myrlet-upload-<24 random characters>` files under the Artifact root and are atomically renamed to the final Artifact ID only after length and SHA-256 verification; temporary files are never exposed for download. Archive uploads stage as private `.myrlet-upload-<24 random characters>.part` files under the Archive root, are verified outside the database writer, and are atomically renamed to the canonical archive path before the metadata row is confirmed. These names are reserved for Hub startup cleanup. The Worker stages directly under the exclusive `.staging-art_<32 hex digits>` namespace. A durable reference in `task.json` owns the copy until confirmation. At exclusive Hub startup, before serving, the Hub discards abandoned reserved temporary files and removes private canonical Artifact and Archive files whose metadata row is absent; it never removes a file referenced by `task_artifacts` or `task_archives`. Failed post-delete Artifact cleanup runs the same unreferenced-only reconciliation while publication is gated.

- Harness binaries, Harness configs, Provider Credentials, Sessions, and Workspaces live **outside** `MYRLET_HOME` and are owned by the Harness/operator. The Myrlet Worker identity remains in `worker/credentials.json`.
- Default logs write to `stdout`/`stderr` for external supervisors (`systemd`, `launchd`, Docker).
- Hub configuration is YAML at `hub/hub.yaml` and accepts only `bindAddr`, `uiEnabled`, `shutdownTimeoutMs`, optional `archiveRetentionDays`, the optional `webhooks` list, and the optional `mcp` block; every other bound is a fixed constant. Environment variables never override it. `archiveRetentionDays`, `mcp.mode`, `mcp.allowAdminToken`, and `mcp.oauth.allowedSubjects`/`allowedEmails` may also be overridden at runtime through Admin `GET`/`PATCH /v1/settings/runtime`, stored as nullable overrides in `hub_settings` and applied without restarting the Hub; `hub.yaml` remains their startup default. Process bootstrap fields (`bindAddr`, `shutdownTimeoutMs`, `uiEnabled`), static `webhooks`, and OAuth `issuer`/`publicResourceUrl`/`jwksUrl` remain file-only. See [`hub.yaml`](#hubyaml) and the owning [Hub Outbound Webhooks](webhooks.md) and [Hub API — Remote MCP](hub-api.md#remote-mcp) sections.

## Single-Instance Locks

- `hub/hub.lock` and `worker/worker.lock` (`0600`) are exclusive, non-blocking OS file locks held for the process lifetime and released by the kernel on any exit, so no stale-lock cleanup is needed.
- `hub`, `worker`, and `myrlet pair` / `myrlet import worker` take their lock before touching any state and exit non-zero naming the holder's PID if it is taken. `myrlet check config` and `myrlet show worker-config`, like other read-only `myrlet` commands, do not lock. `myrlet update worker-config` does not take the Worker lock so an operator can prepare a `SIGHUP` reload of a running Worker; its temporary-file-and-rename replacement is safe alongside a running Worker's reload read.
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
| `space_worker_grants` | Explicit per-Space Worker grant (`space_id`, `worker_id`, `access_level` in `read`/`collaborate`, `created_at_ms`, `updated_at_ms`), keyed by `(space_id, worker_id)`. `general` grants implicitly to every approved Worker. Owned by [Spaces](spaces.md). |
| `prompts` | At most one Markdown Prompt per scope or independent named key (`id`, `text`, `created_at_ms`, `updated_at_ms`), where `id` is `hub`, `space:<spaceId>`, `worker:<workerId>`, or a named key. An absent row means that scope or key has no Prompt. Only the three scoped IDs enter a claim snapshot. Owned by [Scoped Prompts and Context](context.md). |
| `documents` | One row per initialized coordinator Document slot: `id` (`hub:memory`, `space:<spaceId>:board`, or `space:<spaceId>:memory`), nullable `space_id` referencing `spaces(id) ON DELETE CASCADE`, Markdown, positive `revision`, `updated_by_kind` (`admin` or `worker`) with `updated_by_worker_id`, and `updated_at_ms`. An absent row is an uninitialized slot. Owned by [Collaboration — Coordinator-Only Memory and Space Board](collaboration.md#coordinator-only-memory-and-space-board). |
| `document_revisions` | Retained prior Document snapshots keyed by `(doc_id, revision)`, each carrying Markdown, `updated_by_kind`/`updated_by_worker_id`, and `saved_at_ms`. A Document write archives the prior revision in the same transaction and prunes to at most the five most recent prior revisions; rows cascade-delete with their Document. Owned by [Collaboration — Coordinator-Only Memory and Space Board](collaboration.md#coordinator-only-memory-and-space-board). |
| `roles` | Static Role (Task Blueprint) definitions keyed by canonical `name`: `description`, optional `prompt_key`, optional `space_id`, `priority` (integer rank, `0` low / `1` normal / `2` high, default `1`), `tags_json`, `routing_json`, `execution_json`, `created_at_ms`, `updated_at_ms`. Owned by [Space Collaboration — Roles and Readable Handles](collaboration.md#roles-and-readable-handles). |
| `tasks` | One Task row: stored `definition_json` (client-supplied fields that do not have dedicated Task columns, including the execution `completionPolicy`; `title`, `spaceId`, `handle`, `priority`, `parentTaskId`, `sourceTaskId`, and dependency edges live only in their dedicated columns/tables and are never duplicated into the JSON), dedicated `parent_task_id`, `root_task_id`, `depth`, `source_task_id`, `space_id`, nullable `handle`, `priority` (integer rank `0` low / `1` normal / `2` high, default `1`, `CHECK`ed to that set), and `title` columns, `status` (one of the ten Task statuses), `owner_worker_id` ownership metadata, `created_by_worker_id` immutable creator provenance, timestamps, terminal/archive stamps, and the nullable bounded `failure_diagnostic` captured for a zero-round `terminated` report. The partial unique index `idx_tasks_space_active_handle` enforces `handle` uniqueness per `space_id` only for rows matching `WHERE handle IS NOT NULL AND status NOT IN ('finished', 'failed', 'cancelled')`. `idx_tasks_queued_order` on `(status, priority DESC, created_at_ms, id)` supplies the claim order. Owned by [Task model](task-model.md). |
| `messages` | Unified message row (`msg_...` ID) backing both Space Chat (`WHERE space_id = ? AND visibility = 'space'`) and the shared [Operator Inbox](hub-api.md#operator-inbox) (`WHERE in_inbox = 1`): required `space_id REFERENCES spaces(id) ON DELETE CASCADE`, `sender_kind` in `task`/`owner`/`admin` with a `CHECK` matching nullable `task_id` and `sender_worker_id` attribution, `markdown`, optional `decision_json`, `mentions_json` (canonical mention targets), `deliveries_json` (per-mention receipts), `in_inbox` 0/1, `visibility` in `space`/`inbox_only` (default `space`), creation timestamp, shared read timestamp (`read_at_ms`), and nullable withdrawal timestamp (`withdrawn_at_ms`) for an unanswered decision request. There is no content update or `updated_at_ms`; rows are retained indefinitely with no delete operation except Space cascade. |
| `inbox_answers` | At most one durable answer per decision message (`message_id` primary key referencing `messages(id)`), holding the chosen `choice_id` or free `text`, durable responder attribution (`admin` or Worker ID), `answered_at_ms`, and the JSON `TaskControlReply` from the one originating-Task Append (`append_json`). Owned by [Operator Inbox](hub-api.md#operator-inbox); never overwritten, deleted, or silently replayed. |
| `task_dependencies` | Sibling dependency edge (`task_id`, `depends_on_task_id`, `condition` `finished` or `idle`). Same-Space, acyclic, and satisfied only by a `finished` prerequisite or, for `idle`, also a durable Round settled with reason `idle`. |
| `task_claims` | One row per Task claim keyed by `task_id`: claiming `worker_id` and `slot_id`, `executor_kind`, the immutable `claimed_context_json` first-claim snapshot, observed runtime and session facts in `run_json`, `lifecycle_seq` and `lifecycle_digest` for exact retries, `pending_start_request_id`, `last_rejected_request_id`, `claimed_at_ms` and `released_at_ms`. Only unreleased claims participate in the unique `(worker_id, slot_id)` index. Released claims remain available for history and read authorization. Owned by [Worker protocol](worker-protocol.md). |
| `task_rounds` | One durable Round per `(task_id, number)`, with positive monotonic Task-local numbers starting at 1: `started_at_ms`, nullable `ended_at_ms`, nullable `settled_received_at_ms` (the Hub receipt time of the accepted settlement, distinct from the Worker-clock `ended_at_ms`), nullable `reason`, nullable `request_id` of the correlated append that genuinely opened it, the one latest Round-local Progress snapshot plus its typed derived `progress_known_steps` and `progress_completed_steps` counts, nullable Round-owned `result_text` with its own `result_observed_at_ms` and typed derived `has_result`, normalized Usage as `has_usage` plus five nullable counter columns with its own `usage_observed_at_ms` (SQLite INTEGER columns preserve the exact unsigned `u64` counter bits), and optional nullable `tool_duration_ms`/`tool_call_count`/`tool_error_count` columns with `tool_observed_at_ms` (absent for Rounds without tool telemetry). Neither references Activity. At most one open (`ended_at_ms IS NULL`) Round per Task. Owned by [Harness integration](harness-integration.md#rounds). |
| `task_activity` | One row per `(task_id, seq)` holding the [canonical Activity item](hub-api.md#activity-item), with nullable `parent_seq`, optional `roundNumber` in the canonical payload, and nullable `received_at_ms` holding the Hub first-receipt time assigned only on a new insert. The receipt is immutable across updates, retries, replays and restart; a historical NULL stays unknown and is never backfilled. Attribution is immutable on upsert. Plain per-LLM-step `lifecycle` Turn `start`/`end` items are not persisted, and an oversized `toolCall.output` is stored as a bounded UTF-8-safe head+tail preview with `truncated: true` and `originalBytes`. No foreign-key dependency on Round arrival and no reference from Round Result to Activity; see [Activity Round provenance](harness-integration.md#activity-round-provenance). |
| `task_archives` | One verified compressed archive per Task, stored at `hub/archives/<taskId>.gz`, with metadata `task_id`, `storage_path`, `compressed_length`, `raw_length`, `raw_sha256`, `confirmed_at_ms`, `updated_at_ms`, and nullable `pruned_at_ms`. Confirmed bytes never enter SQLite; an optional retention sweep deletes only the file and stamps `pruned_at_ms`, retaining the audit row. |
| `task_artifacts` | Publication intent with display metadata, length, SHA-256 and nullable `source_round_number`. A nullable confirmation time controls visibility. Startup verifies only interrupted publications. Confirmed entries survive lost or corrupt files. Downloads verify bytes on access and return 404 if unavailable. |
| `task_links` | Link metadata (`task_id`, `link_id`, optional `title`, absolute HTTP(S) `url`, nullable `source_round_number`). |
| `schedules` | Standalone Schedule records: canonical `id`, `name`, `enabled`, nullable `next_trigger_at_ms`, nullable `repeat_every_seconds`, stored TaskDefinition template JSON, creator provenance, and creation/update timestamps. Owned by [Task model — Standalone Schedules](task-model.md#standalone-schedules). |
| `schedule_occurrences` | One row per fired occurrence keyed by `(schedule_id, occurrence_at_ms)`, recording the created `task_id`. The unique identity guarantees duplicate trigger recovery creates at most one Task per occurrence. |
| `admin_credentials` | Independently revocable remote CLI/API credentials (`credential_id`, SHA-256 `token_sha256`, `tier` in `'admin' \| 'owner' \| 'readonly'` default `'admin'`, nullable `label`, `created_at_ms`). Revocation deletes the credential row; no plaintext token is stored. Owned by [Admin credential lifecycle](authorization.md#admin-credential-lifecycle). |
| `workers` | Server-controlled `permission_tier` (`worker` or `owner`), Admin-set `name` and Hub-side `draining` switch (boolean, default `false`), approval and revoked state, latest inventory from `worker.hello` or `worker.heartbeat` (including optional display-only `osFamily` in the stored inventory JSON), token hash, and lifecycle timestamps. |
| `capabilities` | Hub-maintained capability list (`name`, `description`, `created_at_ms`). |
| `hub_settings` | Singleton row with `require_worker_approval`, the single shared Web login credential verifier (`web_admin_token_hash`), and nullable runtime-setting overrides (`archive_retention_days`, `mcp_mode`, `mcp_allow_admin_token`, `mcp_oauth_allowed_subjects_json`, `mcp_oauth_allowed_emails_json`); a NULL override falls back to the `hub.yaml` startup default. Local Root is an operating-system capability with no database credential row. |
| `web_admin_sessions` | One row per successful Web login, storing only the SHA-256 verifier of that browser's opaque session credential. The plaintext session exists only in the browser cookie. Rotating or clearing the shared credential deletes every row in the same transaction; sessions have no application expiry. |
| `enrollment_codes` | Short-lived one-time pairing codes, including optional `suggested_worker_id` and `auto_approve` boolean (default `0`; when `1`, redeeming this single code approves the newly paired Worker immediately). |
| `idempotency_keys` | Replayed submit/import/Task management requests, keyed by `(op, caller, key)` so one caller cannot replay another's committed result. |
| `mcp_event_subscriptions` | Dynamic Remote MCP Events registrations keyed by deterministic subscription identity, including OAuth/Admin principal identity, event name, canonical filter arguments, callback URL, encrypted signing-secret reference, expiry, and revocation state. Delivery attempts are best-effort in memory and are not stored in SQLite. Owned by [Unified Notifications, MCP Events, and Shared Attention](mcp-events.md). |
| `webhooks` | Dynamic outbound webhook definitions (`id`, `url`, `events_json`, optional `space_id`/`task_id`/`worker_id`, `enabled`, nullable `secret_nonce`/`secret_ciphertext`, nullable `bearer_nonce`/`bearer_ciphertext`, nullable `headers_nonce`/`headers_ciphertext`, `created_at_ms`, `updated_at_ms`). Signing-secret, bearer-token, and custom static header material are sealed with AES-256-GCM under the Hub-local `hub/mcp-events.key` master key; plaintext is never stored, logged, or returned. Static `hub.yaml` entries remain read-only configuration and are not stored here. Owned by [Hub Outbound Webhooks](webhooks.md). |

The `workers` table's tier, `name`, `draining`, approval, and inventory fields are written only through the paths owned by [Authorization](authorization.md). The `capabilities` table is owned by [Authorization — Capability list](authorization.md#capability-list), the `spaces` table and its `general` seed row by [Spaces](spaces.md), the `prompts` table by [Scoped Prompts and Context](context.md), the `documents` and `document_revisions` tables by [Collaboration — Coordinator-Only Memory and Space Board](collaboration.md#coordinator-only-memory-and-space-board), the `roles` table by [Collaboration — Roles and Readable Handles](collaboration.md#roles-and-readable-handles), the `messages` table by [Collaboration — Space Chat and Unified `messages`](collaboration.md#space-chat-and-unified-messages), and the `webhooks` table by [Hub Outbound Webhooks](webhooks.md).

Binary PUTs share the large-transfer permits. Each attempt is bounded to ten minutes and a thirty-second idle read timeout. A concurrent DELETE of an uploading Artifact returns a retryable 503 until the publication finishes.

### Schema cutover

Hub SQLite has no current format or schema version marker: initialization does not write `PRAGMA user_version`, and no current code reads it. An existing database may retain a value written by an older pre-release build. Initialization creates the catalog and seeds in one transaction only for an empty database, and sets its persistent WAL journal mode. An existing database that carries the full current Myrlet table fingerprint drops any obsolete full-text search tables and triggers, then switches to WAL after the targeted cutovers. When absent, startup adds `admin_credentials.tier` (existing credentials default to `admin`) and `label`, `enrollment_codes.auto_approve` (default `0`), and `webhooks.headers_nonce` and `headers_ciphertext`. In that same pre-release open cutover it removes legacy Coordination Group shell rows (`status IS NULL`), promoting their children to the nearest surviving ancestor and clearing any `source_task_id` that pointed at a removed shell; surviving execution rows are otherwise unchanged. Legacy stored `kind` keys in `tasks.definition_json`, `schedules.definition_json`, and Worker `task.json` `taskDefinition` objects are ignored on read, while new wire input still rejects `kind`. A foreign, unsupported, or incompatible pre-release database is opened as-is without creating, migrating, or validating its schema and is not rewritten, including its journal mode; it fails at first use and must be exported and recreated by the operator. Never silently erase operator data or abandon live executions. Likewise, a `task_activity` row whose `received_at_ms` is NULL has an unknown receipt observation: reads omit it, replays and updates preserve its unknown state, and no migration, Task/Round timestamp or SSE time is substituted for it.


### Retention

The single writer periodically sweeps retained rows to bound their growth without new tables or counters, and the same sweep advances the Task archive lifecycle:

- `enrollment_codes` rows that expired or were consumed are deleted after the pairing-code retention period; a live unredeemed code is never touched.
- `idempotency_keys` rows older than the idempotency retention period are deleted; no caller replays a key that old, so the same key re-applies as a fresh command rather than conflicting.
- `space_worker_grants` rows persist until an Admin revokes them, their Space is deleted (cascade), or the Worker is re-paired after revocation (fresh trust decision clears explicit grants). A revoked Worker's grants remain stored but confer no access while revocation holds.
- Terminal Tasks whose `terminal_at_ms` is at least [the archive delay](#fixed-constants) old are marked with `archived_at_ms`. The stamp is written once and never moved by later sweeps, so archival is idempotent.
- Before abandoned intents are pruned, the Hub reconciles unconfirmed Artifact rows in bounded batches, hashing files outside the writer connection and confirming matching rows. Only then are unconfirmed intents without published content removed after the fixed Artifact upload retention. Deleting an unconfirmed upload never deletes or rewrites the Task, its Activity, or its Deliverable. Confirmed Artifact rows and files do not expire.
- When the effective `archiveRetentionDays` value is configured (runtime `hub_settings` override or the `hub.yaml` startup default), confirmed archive files whose `confirmed_at_ms` is at least that many days old are deleted and their metadata row records `pruned_at_ms` and `updated_at_ms`; the row itself is retained for audit and the archive download returns 404 after pruning. With no value configured, no confirmed archive is expired. A runtime override takes effect on the next maintenance sweep without restarting the Hub.
- Independently of the periodic sweep, Hub-local Root can run `myrlet prune --local --older-than <duration> [--dry-run]` on demand. It deletes only confirmed `hub/archives/<taskId>.gz` files for `finished`, `failed`, or `cancelled` Tasks whose `terminal_at_ms` is older than the threshold, while expired `idempotency_keys` continue to use the fixed retention period. It stamps `pruned_at_ms` and `updated_at_ms` and retains the `task_archives` row and all Task data; it never touches non-terminal Tasks or credentials, Spaces, Roles, Prompts, or Coordinator Documents, and it fails closed on symlinked, non-private, non-regular, or non-canonical archive entries. A real run then runs `PRAGMA wal_checkpoint(PASSIVE)`, `VACUUM`, and `PRAGMA wal_checkpoint(TRUNCATE)`; a dry run changes nothing and reports eligible archive files, expired idempotency keys, and archive bytes. The receipt reports removed archive files, expired idempotency keys, and freed bytes.

The Task archive lifecycle never deletes a Task row or any Task-associated metadata: Task definition and history, dependencies, the claim, Rounds and their Progress, Activity and tool-call records, the Task Result, the Raw Harness Archive metadata row, and Artifact/Link metadata are all retained. The configured archive retention sweep and the explicit `myrlet prune --local` operation are the bounded exceptions for confirmed Raw Harness Archive file bytes; they still leave the Task and its archive metadata intact. The global housekeeping above is independent of that lifecycle.

Retention deletes only rows that can no longer be observed or replayed; it never rewrites Task, Worker, or capability facts. A released claim row is retained for as long as the Task is retained; release records only the safe release time and never erases the claim history.

## Backup archive and Space export

`myrlet backup --local --output <path.tar.gz>` is a Hub-local Root operation executed by the Hub. The Hub writes a private (`0600`) gzip-compressed tar archive atomically and never overwrites an existing destination; a relative `--output` resolves against the CLI's working directory before it reaches the Hub, whose service identity writes the file. The archive's paths are relative to `$MYRLET_HOME/hub/`:

- `hub.sqlite` — a point-in-time copy taken with the SQLite Online Backup API from a separate read-only connection. The snapshot retains WAL journal mode and copies a consistent snapshot while live Hub writes continue; the Hub's single writer connection is not held for the copy.
- `hub.yaml` — when present.
- `archives/<taskId>.gz` and `artifacts/<taskId>/<artifactId>` — every regular file under those roots; reserved in-progress upload staging names (`.myrlet-upload-*`) are excluded.
- `manifest.json` — `{ formatVersion, createdAtMs, hubVersion, files: [{ path, sizeBytes, sha256 }], excluded }`. `files` lists every archived file except the manifest itself; `excluded` explicitly names `admin.sock`, `hub.lock` and `mcp-events.key`.

The Hub never archives `admin.sock`, `hub.lock`, `mcp-events.key`, or live SQLite sidecars (`hub.sqlite-wal`, `hub.sqlite-shm`). Because `mcp-events.key` is excluded from backups, restoring onto a host without the original key makes previously sealed dynamic MCP subscription secrets, dynamic webhook signing secrets, bearer tokens and custom headers unreadable; clients must re-subscribe after restore and operators must re-enter or rotate dynamic webhook secrets and custom header values.

`myrlet restore --local --input <backup.tar.gz> --target <hub-dir>` is the paired offline Local Root operation for a stopped Hub's existing `$MYRLET_HOME/hub/` directory. It requires the OS administrator effective UID (UID 0), does not contact a running Hub or `admin.sock`, and resolves relative `--input` and `--target` paths against the CLI's working directory. The target must be an existing private (`0700`) non-symlink directory; every ancestor is checked to be a non-symlink directory owned by root or the invoking effective user and not writable by non-owner users (a root-owned sticky shared ancestor such as `/tmp` is allowed; any sticky ancestor must be owned by root). Privileged replace and rollback operations run against the target's opened directory descriptor, never re-resolved paths, and restore preserves the target directory's owner and group on the restored tree and `hub.lock` so the Hub service account can start.

Restore verifies `manifest.json` (`formatVersion` 1) and every listed file's size and SHA-256, drains the gzip trailer, and rejects absolute or `..` paths, duplicate entries, unsupported entry types, and paths outside the archived `hub.sqlite`, `hub.yaml`, `archives/`, and `artifacts/` layout. It copies the staged `hub.sqlite` into a private temporary verification directory, rejects a zero-byte or non-Myrlet copy by running `PRAGMA integrity_check` read-only and requiring the current Myrlet tables and seeded `general` Space, then enables WAL journal mode and requires a non-busy `TRUNCATE` checkpoint on only that temporary copy; it installs only the original archived files with private `0600`/`0700` modes, leaves no SQLite sidecars, and never restores `manifest.json`, `admin.sock`, or `hub.lock` from the archive. A target with entries other than `hub.lock` is refused unless `--force` is given, and restore always refuses while the target's `hub.lock` is held. With `--force`, old entries are moved to a same-filesystem backup directory while the target lock is held, the staged tree is installed, any failure rolls the old tree back, and the backup is deleted only after the new target directory is synced.

`myrlet export --space <id> [--since <ms>] --output <path>` is a read-only Space export composed only from authenticated Hub read endpoints. It writes Tasks, Rounds, Usage, Links, Space Chat, and the per-Task Inbox summary as JSONL or Markdown (selected by `--format` or the `.jsonl`/`.md` output extension) and never includes credential tables, tokens, or secret material. `--since <ms>` keeps Tasks updated, Rounds started, and Space Chat messages created at or after the Unix-millisecond timestamp; included Tasks carry their Rounds, Usage, Links, and Inbox summary rows.

## Worker Per-Task Directory and `task.json`

The Worker uses **one versioned lightweight local store** under `MYRLET_HOME/worker/tasks/<taskId>/task.json` — atomic per-Task JSON, loaded into an in-memory index — for task correlation, the claimed `TaskDefinition` and the first-claim Context snapshot (`claimContextSnapshot`), the current Round number, each observed Round's start/end `events.jsonl` boundary byte offsets persisted with its lifecycle observation, the ordered durable FIFO of pending [lifecycle reports](hub-api.md#worker-lifecycle-reporting) with their sequence numbers and the next unused number, pending Result revision intent and its outstanding stamp/hash, pending Deliverable Artifact and Link operations with immutable optional source Round provenance, confirmed content hashes, whether the Hub confirmed the Task's compressed stdout archive. Pending Artifact bytes are staged in the same Task directory under `artifacts/.staging-<artifactId>` so restart recovery does not depend on the original source path. Every upload sends the whole staged object, a failed attempt retries the whole object, and the staged copy is released only after confirmation. There is no separate state, progress, results, or inventory directory, and no task-level Progress file.

The Worker creates `worker/tasks/<taskId>/` (`0700`) before launch and owns `task.json`, `activity.json` (the Activity checkpoint, including the minimum retained correlation/provenance state), the `rounds/` tree, and the private `artifacts/` staging directory. While an interactive Harness is live, its per-Task shim owns `shim.sock` (`0600`) and removes it after the Harness exits. The Harness writes its own `rounds/<number>/progress.json` for the current Round and one Task-wide `result.md`; its stdout is captured into `events.jsonl` and its stderr into `stderr.log`. Progress is Round-local, so the Worker prepares a private directory when the Round begins and a delayed write can never be attributed to a later Round. The file-ownership and size rules are owned by [Harness integration — Progress and Result files](harness-integration.md#progress-and-result-files); Artifact staging and Hub storage are owned by [Deliverables](deliverables.md).

`task.json` carries local `version: 3` so an unreadable or pre-cutover layout is rejected safely rather than misinterpreted. Lifecycle reports are appended to the durable FIFO before network submission, each with its Task-local `seq` starting at 1 and a stable body, and are removed from the FIFO only after the Hub ACKs the matching `seq`. Restart replays the FIFO in order; a stale, gapped or conflicting report is never resubmitted as new work.

`task.json` also records the `executionRef` that identifies one submitted Harness process (boot ID, process-group ID, and group-leader start time) so restart recovery can prove or disprove process identity. See [Worker protocol — Restart recovery](worker-protocol.md#restart-recovery). For an interactive execution launched through the per-Task shim, it additionally records `shimSocket` (the `worker/tasks/<taskId>/shim.sock` path) and `shimPid` (the shim process ID); both fields are absent for plain or direct executions. The `claimContextSnapshot` object holds the immutable first-claim snapshot (`spaceId`, `workerId`, and the three optional Prompt texts); the sibling `taskDefinition` field holds the claimed definition. The local `myrlet context` command reads these two fields rather than mutable Hub state, including after a restart and while the Hub is unreachable. It also records a local `submitError` observation when the Adapter could not start the Harness, a local `terminalAtMs` stamp once handling reached its terminal report, and the Hub's authoritative `archivedAtMs` once the Worker has read it.


### Worker Task-directory retention

The Worker periodically removes a `worker/tasks/<taskId>/` directory only when **all** of these hold: the Hub has marked the Task Archived and at least the fixed [Worker retention period](#fixed-constants) has elapsed since the Hub's `archivedAtMs`; the terminal lifecycle report (Settle/Finish or a cancel answer) is acknowledged and the durable FIFO is empty; no Result revision is outstanding; no Deliverable write or Artifact upload is pending; the `artifacts/` staging directory is empty; the in-memory Activity queue is drained; and any required Harness stdout archive is confirmed by the Hub. The Worker learns `archivedAtMs` through the existing Worker-scoped Task read and persists it in `task.json`; it never starts its own archive clock and never falls back to local terminal time. A missing Hub stamp defers cleanup, including while the Worker is offline or before the Hub's archival sweep runs. An execution in `idle` or `closing` remains live; native turn settlement alone creates no terminal/archive stamp. The completion policy belongs to the existing definition; the live Close latch is not durable storage. A Task that is running, re-adopting a recovered process, awaiting an acknowledgement, still has anything to report, still has a staged Artifact, or still holds an unconfirmed archive is never pruned.

Cleanup removes only that per-Task runtime directory. Confirmed Deliverables / Artifacts are Hub-owned; the local `artifacts/` staging directory inside the Task directory is removed only when it is empty, so cleanup can never discard a pending upload.

## `hub.yaml`

Accepts `bindAddr`, `uiEnabled`, `shutdownTimeoutMs`, optional `archiveRetentionDays`, the optional static `webhooks` list owned by [Hub Outbound Webhooks](webhooks.md) (dynamic webhooks live in SQLite and are managed through the Admin API/CLI), and the optional `mcp` block owned by [Hub API — Remote MCP](hub-api.md#remote-mcp). The keys and defaults are listed under [Overridable defaults](#overridable-defaults).

`archiveRetentionDays`, `mcp.mode`, `mcp.allowAdminToken`, and `mcp.oauth.allowedSubjects`/`allowedEmails` are startup defaults that Admin `GET`/`PATCH /v1/settings/runtime` (`myrlet show settings` / `myrlet update settings`) may override at runtime without restarting the Hub. Overrides live only in the nullable `hub_settings` columns; NULL means fall back to the `hub.yaml` startup default. Runtime changes never rewrite `hub.yaml`, and restarting the Hub does not clear stored overrides; an explicit PATCH `null` (or `--clear-archive-retention-days`) removes an override. `bindAddr`, `uiEnabled`, `shutdownTimeoutMs`, the static `webhooks` list, and `mcp.enabled`/OAuth `issuer`/`publicResourceUrl`/`jwksUrl` remain `hub.yaml`-only bootstrap configuration.

The optional `mcp` block adds no HTTP surface while `enabled` is absent or `false`:

- `enabled` — boolean, default `false`. When false, `POST /mcp`, `GET /mcp`, `DELETE /mcp`, and `GET /.well-known/oauth-protected-resource` return `404 NotFound`.
- `mode` — `read_only` (default), `light_actions`, or `full`; startup default for the effective runtime `mcp.mode`, which controls which shared tools `tools/list` exposes and `tools/call` accepts.
- `allowAdminToken` — boolean, default `false`; startup default for the effective runtime `mcp.allowAdminToken`. When true, per-device CLI/API bearers are accepted on `GET /mcp` and `POST /mcp` subject to [MCP permissions](authorization.md#remote-mcp-resource-server).
- `oauth` — optional OAuth 2.1 Resource Server settings: required `issuer` and `publicResourceUrl`, optional `audience` and `jwksUrl`, and optional `allowedSubjects` / `allowedEmails` string lists that are the startup defaults for the effective runtime allowlists. URLs are absolute `http(s)` URLs. `audience` is optional, but configure it whenever the issuer is shared with other resources so tokens minted for another resource are rejected. When `jwksUrl` is absent, the Hub discovers `jwks_uri` from `<issuer>/.well-known/openid-configuration`; a discovered `jwks_uri` must share the issuer's scheme, host, and port. OIDC discovery and JWKS fetches refuse redirects and environment proxies and require public addresses (plain HTTP loopback is allowed only for an explicit loopback literal or `localhost`). Empty allowlists are accepted at startup but fail closed (every token is rejected); while OAuth is configured, a runtime update that would leave both effective allowlists empty is rejected. No `mcp` setting is written back to SQLite except runtime overrides; discovered JWKS keys are cached only in process memory.

## `worker.yaml`

`$MYRLET_HOME/worker/worker.yaml` describes the Worker's Hub connection and its scheduling inventory at the Worker level; it is YAML only. The Worker reads it at [startup](worker-protocol.md#startup-configuration) and reloads it on `SIGHUP` for reloadable fields using the structural schema and validation below; `myrlet check config` runs that same structural validation plus the local Executable preflight described here. Unknown keys are rejected. It is the sole source of these settings; environment variables never override it. `myrlet show worker-config [--json]` prints the currently validated configuration, and `myrlet update worker-config` edits only the reloadable inventory fields (`slots`, `capabilities`, `executors`, and `models`), runs the same structural validation and Executable preflight as `myrlet check config`, and writes the serialized YAML to a private `0600` temporary sibling before atomically renaming it over `worker.yaml`; invalid input leaves the existing file unchanged, and `hub`, `hubCaFile`, and `shutdownTimeoutMs` are preserved and cannot be changed through that command.

- `hub` — an HTTP(S) base URL with a host and no embedded credentials, query or fragment. A stored Worker credential is valid only for the paired origin.
- `hubCaFile` — optional extra CA bundle for mandatory `wss://` TLS verification.
- `shutdownTimeoutMs` — optional drain bound on `SIGTERM` / `SIGINT` (default 30 s).
- `slots` — Slot count, `0..=256` (default `0`, so a Worker with no Slots never claims). The Worker derives the Slot IDs `slot-1` … `slot-N`; `slotId` stays on the wire and on the Task.
- `capabilities` — a list of Worker-level capability names, chosen from the Hub's [Capability list](authorization.md#capability-list); at most 16 per Worker. Myrlet never installs or probes them.
- `executors` — ordered adapters, each a `kind` (`claude`, `codex`, `pi`, `acp`, or `process`) plus an optional local `path` (default: `/bin/sh` for `process`, otherwise the kind name on `PATH`, including `acp` regardless of alias) and optional `models` list of native CLI model strings, bounded to 32 entries of 128 UTF-8 bytes each (see [Fixed constants](#fixed-constants)).
- Only `process` and `acp` take `args`; for `acp` they are the operator-configured agent invocation (for example `["--profile", "acp"]` for `dsh` or `["acp"]` for `opencode`). A `kind: acp` entry may also declare a unique lowercase `name` alias (`[a-z0-9][a-z0-9-]*`, at most 32 bytes), so one Worker can mount several generic ACP agents (for example named `dsh` and `opencode` entries); an unnamed single `acp` instance remains valid and has the effective alias `acp`. Non-ACP kinds declare no `name` and still appear at most once; ACP instances have unique effective aliases. There are at most 16 Executor entries and 5 distinct kinds (see [Fixed constants](#fixed-constants)).
- The first Executor is the default. The `models` list is operator-maintained and advisory: Myrlet never probes, installs, or validates availability against it. A missing or empty list means the Harness default; a requested `execution.preferredModel` is passed unchanged to ACP through `session/set_model` on the opened Session. Among same-kind ACP instances the Worker uses an exact `routing.preferredExecutorName` match first, then an exact `preferredModel` match against each instance's listed `models`, and otherwise declaration order. There is no Executor `id` or per-Executor execution timeout; the Task's `execution.timeoutSeconds` governs handling. At least one Executor is required when `slots > 0`.
- A configured `path` that is empty, relative with a path separator (it must be absolute or a bare executable name resolved on `PATH`), a blank or duplicate model name, or an invalid/duplicate Executor alias is rejected. `myrlet check config` validates these structural rules and additionally preflights every configured Executor executable in the current environment: the configured `path` (or the default above) must exist, be a regular file rather than a directory, and carry an executable permission bit. It reads filesystem metadata only, never launches a process, reads credentials, or contacts the Hub.

The Worker identity `workerId` is not configured in YAML: it is Hub-assigned at pairing and stored in `worker/credentials.json` (see [Worker protocol](worker-protocol.md#worker-topology-enrollment-and-inventory)). The Worker display `name` is a Hub-stored Worker attribute set by Admin, not a `worker.yaml` field (see [Authorization — Worker trust and approval](authorization.md#worker-trust-and-approval)). The optional display-only `osFamily` is derived from the execution environment running the Worker process, not configured in `worker.yaml`. `hub`, `hubCaFile`, `shutdownTimeoutMs`, and Executor `path` / `args` stay local and are never reported; Executor kinds, optional ACP instance `name` aliases, and their `models` lists are reported in the Worker inventory.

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
  - kind: codex
    models: [gpt-5-codex]
  - kind: acp
    name: dsh
    path: /usr/local/bin/dsh
    args: ["--profile", "acp"]
  - kind: process
    path: /bin/sh
    args: ["-c", "..."]
```

## CLI / API Credential

The CLI/API credential is stored at `$MYRLET_HOME/credentials.json` with owner-only permissions (`0600` on POSIX). For ordinary operator CLI commands (never for `hub`/`worker` daemons, `--local`, or Worker setup commands), an unset `MYRLET_HOME` defaults to `$XDG_CONFIG_HOME/myrlet` (or `$HOME/.config/myrlet`), and `myrlet login` creates the directory (`0700`) if absent. It is a single-Hub record containing the canonical `hubOrigin` (`scheme://host[:port]`), `credentialId`, optional `tier` (`admin`, `owner`, or `readonly`), and the plaintext `token`. When `MYRLET_HUB_URL` is unset, the CLI uses the stored `hubOrigin` as its default Hub URL. The Worker credential remains separate at `$MYRLET_HOME/worker/credentials.json`. This is a local credential store for the trusted operator's CLI machine; in the normal remote-admin flow, it is not the Hub/Worker service volume. Socket-based `--local` commands use the Hub's explicit `$MYRLET_HOME` only to locate `hub/admin.sock` and do not write this credential file. Offline `restore --local` does not consult that root.

Credential discovery, Hub-origin binding, and the fail-closed rules are
owned by [Authorization — Admin CLI credentials](authorization.md#admin-cli-credentials) and the
[CLI reference](../../skills/myrlet/references/cli.md). Without `MYRLET_CREDENTIAL_MODE`, ordinary Hub commands prefer
`MYRLET_ADMIN_TOKEN`, then the root-level file. Commands allowing a Worker credential may
fall back to `worker/credentials.json` if the root file is absent, unsafe or unreadable; a readable
but rejected credential fails closed. With
`MYRLET_CREDENTIAL_MODE=worker` (set by the Worker for launched Harnesses), only the bound Worker
credential is used and there is no Admin fallback. This layout and mode do not isolate same-UID processes; see
[Authorization — Non-Invasive Harness Boundary](authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox).
The Hub stores only the corresponding verifier in `admin_credentials`.

Hub Local Root is not a token or a persisted secret. It is granted only to the trusted local operating-system administrator identity through the Hub-local control path; it is not stored in `MYRLET_HOME`, SQLite, or an environment variable.

## Environment Variables

Hub and Worker configuration lives only in YAML; environment variables never override `hub.yaml` or `worker.yaml`.

| Variable | Used by | Meaning |
| --- | --- | --- |
| `MYRLET_HOME` | Hub, Worker, CLI | Absolute data root on a local filesystem, outside any Git checkout. Required explicitly for `hub`, `worker`, socket-based `--local` operations and Worker setup commands. Offline `restore --local` uses the explicit target instead; ordinary operator CLI commands default to `$XDG_CONFIG_HOME/myrlet` (or `$HOME/.config/myrlet`) when unset. |
| `MYRLET_ADMIN_TOKEN` | CLI only | Optional non-interactive override containing an ordinary revocable CLI/API credential (`admin`, `owner`, or `readonly`; the Hub enforces the stored tier server-side). The Hub ignores it; it never grants Local Root authority. Do not set it on a Worker service; the Worker removes it from every Harness environment, and `MYRLET_CREDENTIAL_MODE=worker` ignores it. |
| `MYRLET_CREDENTIAL_MODE` | CLI only | Set to `worker` by the Worker for every launched Harness. The CLI uses only `worker/credentials.json` bound to the configured Hub; missing, invalid, or unmatched credentials fail closed with no Admin fallback. Absent or empty preserves ordinary lookup. This selects an identity and is not same-UID credential isolation. |
| `MYRLET_HUB_URL` | CLI | Hub base URL; the CLI has no YAML. When unset, falls back to the stored `hubOrigin` in `$MYRLET_HOME/credentials.json`, then `http://127.0.0.1:4140`. Set from the Worker's configured `hub` for launched Harnesses. |
| `MYRLET_HUB_CA_FILE` | CLI | Optional additional PEM trust roots; set from the Worker's configured `hubCaFile` for launched Harnesses, unset when none is configured. TLS verification remains enabled. |
| `MYRLET_WORKER_EXECUTION_BOUNDARY` | Worker | `shared` explicitly accepts a `MYRLET_HOME` that also holds Hub state; unset or empty fails closed on a detected footprint and any other value is a configuration error. This acknowledgement is not configuration and overrides no `worker.yaml` key; the rule is owned by [Authorization — Non-Invasive Harness Boundary](authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox). |

## Fixed Constants

These bounds are fixed and are not configurable.

| Constant | Value | Meaning |
| --- | --- | --- |
| Task Tree depth | 5 levels including the Root (`depth` 1..=5) | Maximum hierarchy depth. |
| Space id | ASCII token, ≤ 64 chars | Stable identifier: ASCII alphanumerics and `.`, `_`, `:`, `+`, `-`; `.` and `..` are rejected; default `general`. |
| Space name | 128 chars | Nonblank display name. |
| Prompt text | 64 KiB UTF-8 | Maximum one scoped or named Markdown Prompt; only the three scoped Prompts are measured against the claim budget below. |
| Named Prompt key | `[a-z0-9][a-z0-9._-]{0,63}`, ≤ 64 chars | Independent named Prompt ID; `hub`, `space`, and `worker` are reserved. |
| Document Markdown | 64 KiB UTF-8 | Maximum Markdown of one `hub:memory`, `space:<id>:board`, or `space:<id>:memory` Document. |
| Document revision history | 5 prior revisions | Maximum retained prior snapshots per Document. |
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
| Task required capabilities | 16 | Same bound and name syntax as Worker inventory. |
| Task `clientRef` | 128 UTF-8 bytes | Maximum optional bundle-local Task reference. |
| Task `preferredModel` | 128 UTF-8 bytes | Maximum optional pass-through Harness model string. |
| Cancel reason | 4 KiB UTF-8 | Maximum `reason` in `POST /v1/tasks/{id}/cancel`; a longer value is `400 InvalidInput`. |
| Termination diagnostic | 2 KiB UTF-8 | Maximum `diagnostic` on a zero-round `terminated` lifecycle event and the stored `failureDiagnostic`; the Worker captures the Harness stderr head within this bound. |
| Bundle size | 100 Tasks | Maximum Tasks in one atomic import. |
| Related-summary page | 200 summaries | One-hop related-Task page, ordered by `(createdAtMs, id)`. |
| WSS frame size | 512 KiB | Maximum size of one WSS frame. |
| Active Worker WSS sessions | 128 | Hub-wide admitted Worker WSS upgrade tasks. The fixed semaphore is acquired after credential authentication and before the `101` upgrade; overflow returns `503`, and the permit drops on exit or failure. |
| WSS retained task IDs | 256 | Maximum `retainedTaskIds` entries in one `worker.hello`, including duplicate entries; a larger array closes the session as a protocol error before Store access. Accepted values are deduplicated once for O(1) cancellation-replay membership. |
| Inventory payload | 256 KiB, `slots` ≤ 256 | Maximum `worker.hello` inventory; at most 256 Slots. |
| Heartbeat interval | 5 s | Fixed liveness keepalive interval. |
| Lease TTL | 15 s | Fixed connection lease. |
| Last-seen persistence interval | 60 s | Minimum interval between stored `lastSeenAtMs` writes for one live connection; admission and session end also store it. Online state never depends on it. |
| Heartbeat live task IDs | 256 Task IDs | Maximum `liveTaskIds` entries in one `worker.heartbeat`, matching the Slot bound; a larger array closes the session as a protocol error. The heartbeat carries liveness and current-connection freshness only and never a business transition. |
| Cancel replay bound | 10 s | Maximum time a `worker.hello` cancellation replay may hold session admission; a stalled socket or Store failure closes the session so the next `hello` retries. |
| Executor entries per Worker | 16 entries; 5 distinct kinds | Maximum configured `executors` entries, including named ACP instances, and maximum distinct Executor kinds. |
| Request body | 2 MiB | Maximum command request body. |
| Bundle request body | 1 MiB | Maximum Bundle import request body. |
| Request timeout | 30 s | Maximum command request duration (health, SSE, WSS excluded). The Inbox answer route applies this bound separately to body reading and the post-body answer phase, and once preflight authorizes forwarding its detached relay-and-record task keeps the gates and its dedicated relay permit until the Append outcome is persisted even if the HTTP request deadline or disconnect drops the response. For archive and Artifact downloads it bounds response preparation (Store load, verification, decompression, file read), not the streamed body; a timed-out preparation keeps its download permit until the running blocking work exits. Clients also bound the SSE handshake and each idle read of a streamed Artifact download by this value; an established SSE stream has no total bound. |
| Task or Inbox page | 2 MiB | Encoded message array or Task array on a Snapshot, list or tree, with at least one item when available. Continue lists with the last returned key. |
| Inbox decision choices | 16 choices; ID `[A-Za-z0-9_-]` 1–32 bytes; label 256 UTF-8 bytes | Maximum immutable suggested choices on one decision request; IDs are unique within the message and labels are nonblank. |
| Inbox answer text | 60 KiB UTF-8 | Maximum nonblank free-text answer; bounded so the attributed Task Append text stays within the 64 KiB control message bound. |
| Inbox summary page | 100 Tasks max, default 50 | Maximum per-Task pending-decision and unread-notice summary entries in one `GET /v1/inbox/summary` page. |
| Space Chat page | 50 max, default 20 | Maximum `limit` for `GET /v1/spaces/{spaceId}/messages`; `before` continues older pages and the 2 MiB page bound can shorten a page. |
| Space Chat mentions | 5 unique targets | Maximum deduplicated explicit mentions routed or recorded on one Space Chat message; `@all` is always rejected. |
| Space Chat ping-pong guard | 5 task-to-task mentions / 10 s per unordered Task pair | Lightweight in-memory anti-ping-pong limit; excess mentions record `rate_limited` without relaying, and a Hub restart clears the guard. |
| Concurrent large JSON reads | 8 | Task projections, fleet, statistics, and Snapshot. A permit covers preparation (30 s timeout) through body delivery to HTTP. |
| Concurrent requests | 128 | Maximum concurrent commands covering validation and Store work (over-limit returns `413` / `408` / `503`). |
| Concurrent Worker relays | 128 per pool | Separate Hub-wide pools for live Task control relays, detached Space Chat mention relay-and-record tasks, and detached Inbox answer relay-and-record tasks. The shared command permit is released after validation or preflight and before Worker relay I/O; overflow returns `503`. |
| Concurrent webhook connectivity tests | 4 | Explicit `POST /v1/webhooks/{id}/test` outbound attempts, independent of the shared command permit and the background delivery dispatcher. Target validation and lookup release the shared command permit before outbound I/O; overflow returns `503`. |
| Concurrent uploads | 4 | Privately staged binary uploads (raw archive and Artifact). Over-limit requests return `503`. |
| Concurrent downloads | 4 | Raw archive and Artifact downloads, independent of the upload pool. A download may buffer up to 128 MiB. Over-limit requests return `503`. |
| Pairing-code retention | 24 h | Redeemed or expired `enrollment_codes` rows are swept after this age. |
| Idempotency-key retention | 7 d | `idempotency_keys` rows older than this are swept. |
| Native control bound | 10 s | Maximum Adapter-side wait for a native response while answering one `append` control request. The Worker runtime gives up on the Adapter after this bound plus a 500 ms margin (10.5 s), strictly below the control reply timeout. |
| Native reconcile bound | 60 s | Reconciliation bound for a native prompt whose state was never established: no response, no turn-start record and no settlement. On expiry the execution ends through the ordinary close path, so a Task with no whole-execution timeout cannot hold a Slot indefinitely. It never implies settlement, replays the prompt, or terminates a turn that native evidence established. |
| Control reply timeout | 15 s | How long the Hub waits for the claiming Worker's `task.control_result` before answering `uncertain`. |
| Worker Task-directory retention | 72 h after `archived_at_ms` | A settled per-Task directory is pruned this long after the Hub's archive stamp, and only after required archive confirmation, no pending Deliverable writes, and no staged Artifact files. |
| Task archive delay | 24 h after `terminal_at_ms` | A terminal (`finished`, `failed`, or `cancelled`) Task is marked Archived by the Hub this long after its first terminal observation. |
| Task archive compressed size | 32 MiB | Maximum total compressed Harness stdout archive; a stream that would exceed it returns `413 ArchiveTooLarge`. |
| Task archive uncompressed size | 128 MiB | Maximum decompressed Harness stdout archive, enforced by the Hub independently of the Worker-declared `rawLength`; a larger declaration returns `413 ArchiveTooLarge`. |
| Snapshot page | 500 Tasks | Maximum Task summaries in one Snapshot. |
| Task rounds page | 100 max, default 20 | Maximum `limit` for `GET /v1/tasks/{id}/rounds`; `after` continues ascending and an out-of-range value is rejected, never clamped. |
| Final observation cutoff | 4 attempts, 150 ms apart | Bounded retry for a torn or unsafe final Round Progress or Task Result read at handling end. A later complete snapshot is synced; reaching the cutoff preserves the last Hub value and never invents absence. |
| Progress size | 64 KiB file / 16 KiB compact report | Worker bounds each Round's raw `rounds/<number>/progress.json` and the compact UTF-8 encoding of its known fields (the ordered step array). The HTTP request body has its own bound above. |
| Result text size | 64 KiB | Maximum Task-wide `result.md` text (Task Result). |
| Round output text | 64 KiB UTF-8 | The independent Round Result report uses the existing Activity text bound; it is not an Activity reference. |
| Reasoning text | 8 KiB UTF-8 | Maximum `reasoning.text` bytes per Activity item, including its explicit head+tail truncation marker; the Worker bounds it at emission and the Hub repeats the guardrail before persistence. The raw archive keeps the exact emitted bytes. |
| Reasoning payload JSON | 8 KiB | Maximum serialized `payload_json` bytes persisted for one `reasoning` Activity item. When JSON escaping expands a within-8 KiB preview past the budget, the Hub re-shrinks the text with one marker while preserving the true omitted count (then clears `text` if only marker-less text fits); when non-text fields alone exceed the budget, the canonical `omitted` placeholder is stored with `omittedBytes` equal to the original encoded size and immutable Round attribution preserved. |
| Tool call output preview | 4 KiB UTF-8 | Maximum `toolCall.output` bytes persisted per Activity item, including its explicit head+tail truncation marker; the Worker bounds it at emission and the Hub repeats the guardrail before persistence, setting `truncated: true` and `originalBytes`. The raw archive keeps the exact emitted bytes. |
| Tool call payload JSON | 8 KiB | Maximum serialized `payload_json` bytes persisted for one `toolCall` Activity item. When JSON escaping expands a within-4 KiB preview past the budget, the Hub re-shrinks the preview with one marker while preserving the true `originalBytes` (then clears `output` if only marker-less output fits); when non-output fields alone exceed the budget, the canonical `omitted` placeholder is stored with `omittedBytes` equal to the original encoded size and immutable Round attribution preserved. |
| Artifacts per Task | 32 | Maximum confirmed or publishing Artifact entries. |
| Links per Task | 32 | Maximum Links in one Deliverable. |
| Artifact file size | 128 MiB | Maximum size of one Artifact. |
| Artifact bytes per Task | 512 MiB | Maximum aggregate size of confirmed and publishing Artifacts. |
| Artifact filename | 255 UTF-8 bytes | Maximum stored display filename; never used as a filesystem path. |
| Link title | 256 characters | Maximum optional display title. |
| Link URL | 2048 UTF-8 bytes | Maximum absolute HTTP(S) URL. |
| Artifact upload retention | 24 h | Abandoned intents without content are swept after this age; confirmed Artifacts never expire. |
| Metric sample cadence | 10 s | Fixed Worker sampling interval; `intervalMs` records the actual elapsed measurement window. The latest sample rides in the Worker heartbeat and is kept only in Hub memory for the current connection. |
| Metric freshness budget | 30 s | A latest sample accepted within this window is `fresh`, otherwise `stale`; no sample is `neverReported`. Hub restart or connection loss also makes the snapshot `neverReported`. |
| SSE revalidation tick | 60 s | Periodic fallback revalidation of a Worker stream. |
| SSE replay ring | 2,000 events | In-memory recent positioned Hub events retained for `after_event` replay; older cursors receive `resyncRequired`. |
| SSE live backlog | 128 events | Per-subscriber bounded broadcast backlog; a lagging live subscriber disconnects and resumes via `after_event` or authoritative HTTP reads. |
| Concurrent live SSE streams | 128 | Shared by `GET /v1/events` and `GET /mcp`. The permit is acquired before subscribing or resolving replay and held by the response body; overflow returns `503`. |
| Concurrent MCP attention watches | 32 | Hub-wide long-poll `myrlet_watch_attention` permits. Store polls still borrow command permits; overflow rejects immediately without subscribing or polling. |
| Concurrent MCP event verifications | 8 | Hub-wide outbound DNS/HTTPS callback verification permits for Remote MCP `events/subscribe`, independent of command permits. Overflow returns JSON-RPC `ResourceExhausted`; pre- and post-verification Store work still borrows command permits. |
| OAuth JWKS refresh waiters | 64 | Maximum concurrent callers waiting for one shared in-flight OIDC discovery/JWKS refresh; overflow returns `503`. Invalid-signature refresh attempts claim their cooldown before waiting. |
| Active MCP Events subscriptions | 256 global / 32 per principal | New or reactivated subscription identities over either fixed cap are rejected before callback verification; refreshing an already-active identity remains allowed. |
| Webhooks per static config or dynamic table | 64 entries | Maximum static `hub.yaml` entries and maximum rows in the dynamic `webhooks` table; updates and deletes remain allowed when full. |
| Webhook id | `[a-z0-9][a-z0-9._-]*`, ≤ 64 chars | Unique entry id within `hub.yaml` or the dynamic `webhooks` table; a dynamic id cannot collide with a static entry. |
| Webhook URL | 2048 UTF-8 bytes | Absolute `https://` URL, or loopback `http://`, without embedded credentials. Applies to static and dynamic entries. |
| Webhook secret | 256 UTF-8 bytes | Optional HMAC-SHA256 signing secret for static or dynamic entries; never logged or returned. |
| Webhook bearer token | 512 UTF-8 bytes | Optional `Authorization: Bearer` token for static or dynamic entries; no control characters; never logged or returned. |
| Webhook events per entry | 1..=6 | Nonempty, duplicate-free subscription list from the fixed event set. |
| Webhook delivery timeout | 10 s | Per-attempt delivery timeout; the explicit connectivity test shares it and makes one attempt with no retries. |
| Recent webhook delivery receipts | 50 receipts | Bounded in-memory ring of the most recent completed deliveries across all webhooks, newest first on read, cleared on Hub restart; never stores secrets, request bodies, target URLs, or response bodies. |
| Webhook retries | 3 retries at 1 s / 5 s / 15 s | Bounded retry delays after a failed attempt; four attempts in total. |
| Webhook queue and concurrency | 256 events, 8 in-flight deliveries | Bounded in-memory fan-out; overflow drops the event with a warning. |

## Overridable Defaults

These values are defaults that an operator may override; every other bound is fixed. For the runtime-overridable settings below, an Admin `PATCH /v1/settings/runtime` override takes precedence over the `hub.yaml` startup default until explicitly reset.

| Setting | Default | Override | Meaning |
| --- | --- | --- | --- |
| Hub bind address | `127.0.0.1:4140` | `bindAddr` in `hub.yaml` | Address the Hub listens on. |
| UI enabled | `true` | `uiEnabled` in `hub.yaml` | Serve the embedded Web UI. |
| Hub shutdown timeout | 30 s | `shutdownTimeoutMs` in `hub.yaml` | In-flight drain on `SIGTERM` / `SIGINT`. |
| Hub archive retention | unlimited (no pruning) | `archiveRetentionDays` in `hub.yaml`, or runtime `archiveRetentionDays` via `PATCH /v1/settings/runtime` | Delete confirmed archive file bytes this many days after `confirmed_at_ms` and stamp `pruned_at_ms`; metadata remains. Must be a positive number of days. A runtime override applies on the next maintenance sweep. |
| Outbound webhooks | none | `webhooks` in `hub.yaml` | Static high-signal event subscriptions; see [Hub Outbound Webhooks](webhooks.md). |
| Remote MCP | disabled (`mode: read_only`, `allowAdminToken: false`) | `mcp` in `hub.yaml`; runtime overrides for `mcp.mode`, `mcp.allowAdminToken`, `mcp.oauth.allowedSubjects`, `mcp.oauth.allowedEmails` via `PATCH /v1/settings/runtime` | Opt-in `POST /mcp` and OAuth protected-resource metadata; see [Hub API — Remote MCP](hub-api.md#remote-mcp). Runtime overrides apply immediately without restarting; OAuth allowlists fail closed and cannot both be cleared while OAuth is configured. |
| Worker shutdown timeout | 30 s | `shutdownTimeoutMs` in `worker.yaml` | Drain of active work on `SIGTERM` / `SIGINT`. |
| Worker Hub URL | required | `hub` in `worker.yaml` | Hub base URL the Worker connects to. |
| Worker Hub CA bundle | Mozilla roots only | `hubCaFile` in `worker.yaml` | Extra trust anchors added to the Mozilla roots for mandatory `wss://` TLS verification. |
