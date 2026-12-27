CREATE TABLE IF NOT EXISTS spaces (
    id            TEXT PRIMARY KEY NOT NULL,
    name          TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

INSERT OR IGNORE INTO spaces (id, name, created_at_ms, updated_at_ms)
VALUES ('general', 'General', 0, 0);

CREATE TABLE IF NOT EXISTS prompts (
    id            TEXT PRIMARY KEY NOT NULL,
    text          TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

-- Fixed coordinator-only Markdown slots: hub:memory, space:<id>:board, and
-- space:<id>:memory. Space-scoped rows cascade-delete with their Space.
CREATE TABLE IF NOT EXISTS documents (
    id                   TEXT PRIMARY KEY NOT NULL,
    space_id             TEXT REFERENCES spaces(id) ON DELETE CASCADE,
    markdown             TEXT NOT NULL,
    revision             INTEGER NOT NULL CHECK (revision >= 1),
    updated_by_kind      TEXT NOT NULL CHECK (updated_by_kind IN ('admin', 'worker')),
    updated_by_worker_id TEXT REFERENCES workers(worker_id),
    updated_at_ms        INTEGER NOT NULL,
    CHECK (
        (space_id IS NULL AND id = 'hub:memory')
        OR (space_id IS NOT NULL AND (id = 'space:' || space_id || ':board' OR id = 'space:' || space_id || ':memory'))
    ),
    CHECK (
        (updated_by_kind = 'admin' AND updated_by_worker_id IS NULL)
        OR (updated_by_kind = 'worker' AND updated_by_worker_id IS NOT NULL)
    )
);

-- Prior Document snapshots retained for rollback; pruning keeps at most the five most
-- recent prior revisions per Document in the same write transaction.
CREATE TABLE IF NOT EXISTS document_revisions (
    doc_id               TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
    revision             INTEGER NOT NULL CHECK (revision >= 1),
    markdown             TEXT NOT NULL,
    updated_by_kind      TEXT NOT NULL CHECK (updated_by_kind IN ('admin', 'worker')),
    updated_by_worker_id TEXT REFERENCES workers(worker_id),
    saved_at_ms          INTEGER NOT NULL,
    PRIMARY KEY (doc_id, revision),
    CHECK (
        (updated_by_kind = 'admin' AND updated_by_worker_id IS NULL)
        OR (updated_by_kind = 'worker' AND updated_by_worker_id IS NOT NULL)
    )
);

CREATE TABLE IF NOT EXISTS roles (
    name          TEXT PRIMARY KEY NOT NULL,
    description   TEXT NOT NULL DEFAULT '',
    prompt_key    TEXT,
    space_id      TEXT REFERENCES spaces(id),
    priority      INTEGER NOT NULL DEFAULT 1,
    tags_json     TEXT NOT NULL DEFAULT '[]',
    routing_json  TEXT NOT NULL DEFAULT '{}',
    execution_json TEXT NOT NULL DEFAULT '{}',
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS tasks (
    id                     TEXT PRIMARY KEY NOT NULL,
    parent_task_id         TEXT,
    root_task_id           TEXT NOT NULL,
    depth                  INTEGER NOT NULL,
    source_task_id         TEXT REFERENCES tasks(id),
    space_id               TEXT NOT NULL REFERENCES spaces(id),
    handle                 TEXT,
    priority               INTEGER NOT NULL DEFAULT 1 CHECK (priority IN (0, 1, 2)),
    title                  TEXT NOT NULL,
    definition_json        TEXT NOT NULL,
    status                 TEXT NOT NULL,
    owner_worker_id        TEXT,
    created_by_worker_id   TEXT,
    cancel_state           TEXT,
    cancel_reason          TEXT,
    deliverable_result_markdown TEXT,
    deliverable_result_sha256 TEXT,
    deliverable_result_observed_at_ms INTEGER,
    deliverable_result_recorded_at_ms INTEGER,
    created_at_ms          INTEGER NOT NULL,
    updated_at_ms          INTEGER NOT NULL,
    finished_at_ms         INTEGER,
    terminal_at_ms         INTEGER,
    archived_at_ms         INTEGER,
    failure_diagnostic     TEXT
);

-- One claim per Task, retained until the Worker proves execution is gone (Finish) or
-- definitely never launched. `released_at_ms` frees the Slot; the row stays for history.
-- `last_rejected_request_id` is the durable correlation fence for an actionable idle start.
CREATE TABLE IF NOT EXISTS task_claims (
    task_id                  TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    worker_id                TEXT NOT NULL REFERENCES workers(worker_id),
    slot_id                  TEXT NOT NULL,
    executor_kind            TEXT NOT NULL,
    claimed_at_ms            INTEGER NOT NULL,
    claimed_context_json     TEXT NOT NULL,
    -- Ordered lifecycle report fence: the last contiguous sequence and its digest.
    lifecycle_seq            INTEGER NOT NULL DEFAULT 0,
    lifecycle_digest         TEXT,
    -- The accepted idle input that may open the next Round; cleared on Begin/Rejected.
    pending_start_request_id TEXT,
    -- The last request the serialized driver rejected; matches a `starting` wait, never idle.
    last_rejected_request_id TEXT,
    -- Retained run facts, independent of per-Round usage and of claim release.
    run_json                 TEXT,
    released_at_ms           INTEGER
);

-- At most one active claim per (worker, slot): Slot exclusivity is a database fact.
CREATE UNIQUE INDEX IF NOT EXISTS idx_task_claims_active_slot
    ON task_claims(worker_id, slot_id) WHERE released_at_ms IS NULL;
-- Worker-scoped reads and Task authorization key on the claim row.
CREATE INDEX IF NOT EXISTS idx_task_claims_worker ON task_claims(worker_id);

-- Declared dependency edges. A Task row is inserted before its edges, so the immediate
-- Task FKs are satisfiable in insertion order. `condition` is `finished` or `idle`;
-- readiness is always derived from these durable edges and the prerequisite's durable state.
CREATE TABLE IF NOT EXISTS task_dependencies (
    task_id            TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    depends_on_task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    condition          TEXT NOT NULL CHECK (condition IN ('finished', 'idle')),
    PRIMARY KEY (task_id, depends_on_task_id)
);

-- Explicit per-Space Worker grants. `general` grants collaborate to every approved Worker
-- without a row here; every other Space is restricted until an Admin writes one of these.
CREATE TABLE IF NOT EXISTS space_worker_grants (
    space_id       TEXT NOT NULL REFERENCES spaces(id) ON DELETE CASCADE,
    worker_id      TEXT NOT NULL REFERENCES workers(worker_id) ON DELETE CASCADE,
    access_level   TEXT NOT NULL CHECK (access_level IN ('read', 'collaborate')),
    created_at_ms  INTEGER NOT NULL,
    updated_at_ms  INTEGER NOT NULL,
    PRIMARY KEY (space_id, worker_id)
);

CREATE INDEX IF NOT EXISTS idx_space_worker_grants_worker
    ON space_worker_grants(worker_id, space_id);

-- One row per contiguous interval of actual work. Round numbers are Task-local from 1.
-- Progress, Result text and Usage are Round-owned. None of them reference Activity.
CREATE TABLE IF NOT EXISTS task_rounds (
    task_id                  TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    number                   INTEGER NOT NULL,
    started_at_ms            INTEGER NOT NULL,
    ended_at_ms              INTEGER,
    settled_received_at_ms   INTEGER,
    reason                   TEXT,
    request_id               TEXT,
    progress_json            TEXT,
    progress_known_steps     INTEGER NOT NULL DEFAULT 0 CHECK (progress_known_steps >= 0),
    progress_completed_steps INTEGER NOT NULL DEFAULT 0 CHECK (progress_completed_steps >= 0),
    progress_observed_at_ms  INTEGER,
    progress_first_accepted_at_ms INTEGER,
    progress_received_at_ms  INTEGER,
    result_text              TEXT,
    has_result               INTEGER NOT NULL DEFAULT 0 CHECK (has_result IN (0, 1)),
    result_observed_at_ms    INTEGER,
    has_usage                INTEGER NOT NULL DEFAULT 0 CHECK (has_usage IN (0, 1)),
    -- Unsigned 64-bit counters keep the exact u64 bit pattern in SQLite's signed 64-bit
    -- INTEGER; Rust decodes the bits back to u64 so the full wire range round-trips.
    usage_input_tokens       INTEGER,
    usage_output_tokens      INTEGER,
    usage_cache_read_tokens  INTEGER,
    usage_cache_write_tokens INTEGER,
    usage_reasoning_tokens   INTEGER,
    usage_observed_at_ms     INTEGER,
    -- Optional tool-call telemetry; NULL on rows from before it was observed.
    tool_duration_ms         INTEGER CHECK (tool_duration_ms >= 0),
    tool_call_count          INTEGER CHECK (tool_call_count >= 0),
    tool_error_count         INTEGER CHECK (tool_error_count >= 0),
    tool_observed_at_ms      INTEGER,
    PRIMARY KEY (task_id, number),
    CHECK (number > 0)
);

-- At most one open Round per Task.
CREATE UNIQUE INDEX IF NOT EXISTS idx_task_rounds_open
    ON task_rounds(task_id) WHERE ended_at_ms IS NULL;

-- Task-global Activity sequence. The canonical payload carries optional Round provenance;
-- the row has no Round foreign-key dependency.
CREATE TABLE IF NOT EXISTS task_activity (
    task_id        TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    seq            INTEGER NOT NULL,
    parent_seq     INTEGER,
    payload_json   TEXT NOT NULL,
    -- Hub-assigned first-successful-insert receipt time. Immutable on upsert; historical
    -- rows with unknown receipt stay NULL and are never backfilled.
    received_at_ms INTEGER,
    PRIMARY KEY (task_id, seq)
);


-- One row per Artifact of a Task's one Deliverable. Bytes live under
-- hub/artifacts/{taskId}/{artifactId}; unconfirmed rows are not exposed in Task detail.
CREATE TABLE IF NOT EXISTS task_artifacts (
    task_id             TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    artifact_id         TEXT NOT NULL,
    name                TEXT NOT NULL,
    media_type          TEXT,
    size_bytes          INTEGER NOT NULL,
    sha256              TEXT NOT NULL,
    source_round_number INTEGER,
    created_at_ms       INTEGER NOT NULL,
    confirmed_at_ms     INTEGER,
    PRIMARY KEY (task_id, artifact_id)
);

-- One row per Link of a Task's one Deliverable: metadata only, never fetched.
CREATE TABLE IF NOT EXISTS task_links (
    task_id             TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    link_id             TEXT NOT NULL,
    title               TEXT,
    url                 TEXT NOT NULL,
    source_round_number INTEGER,
    PRIMARY KEY (task_id, link_id)
);

CREATE TABLE IF NOT EXISTS workers (
    worker_id        TEXT PRIMARY KEY NOT NULL,
    token_sha256     TEXT NOT NULL,
    revoked          INTEGER NOT NULL DEFAULT 0,
    approval         TEXT NOT NULL DEFAULT 'pending',
    permission_tier  TEXT NOT NULL DEFAULT 'worker',
    draining         INTEGER NOT NULL DEFAULT 0 CHECK (draining IN (0, 1)),
    name             TEXT,
    inventory_json   TEXT,
    last_seen_at_ms  INTEGER,
    created_at_ms    INTEGER NOT NULL,
    rotated_at_ms    INTEGER
);

CREATE TABLE IF NOT EXISTS capabilities (
    name          TEXT PRIMARY KEY NOT NULL,
    description   TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS hub_settings (
    singleton               INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    require_worker_approval INTEGER NOT NULL,
    -- The one shared Web login credential verifier. A legacy randomly generated Web Admin
    -- Token stores its lowercase hex SHA-256; an operator-chosen passphrase stores a
    -- PBKDF2-HMAC-SHA256 verifier string. At most one credential is provisioned.
    web_admin_token_hash    TEXT,
    -- Nullable runtime overrides; NULL falls back to the hub.yaml startup default.
    archive_retention_days INTEGER
        CHECK (archive_retention_days IS NULL OR archive_retention_days > 0),
    mcp_mode TEXT
        CHECK (mcp_mode IS NULL OR mcp_mode IN ('read_only', 'light_actions', 'full')),
    mcp_allow_admin_token INTEGER
        CHECK (mcp_allow_admin_token IS NULL OR mcp_allow_admin_token IN (0, 1)),
    mcp_oauth_allowed_subjects_json TEXT,
    mcp_oauth_allowed_emails_json TEXT
);

INSERT OR IGNORE INTO hub_settings (singleton, require_worker_approval, web_admin_token_hash)
VALUES (1, 1, NULL);

-- One opaque random browser session credential per successful Web login, stored only as a
-- SHA-256 verifier. Rotation or clearance of the shared Web credential deletes every row,
-- so all previously issued browser sessions stop authenticating at once.
CREATE TABLE IF NOT EXISTS web_admin_sessions (
    session_sha256 TEXT PRIMARY KEY NOT NULL,
    created_at_ms  INTEGER NOT NULL
);

-- Independently revocable remote CLI/API credentials: one SHA-256 verifier each,
-- never plaintext. Local Root is an OS capability and has no row here.
CREATE TABLE IF NOT EXISTS admin_credentials (
    credential_id TEXT PRIMARY KEY NOT NULL,
    token_sha256  TEXT NOT NULL,
    tier          TEXT NOT NULL DEFAULT 'admin'
                  CHECK (tier IN ('admin', 'owner', 'readonly')),
    label         TEXT,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS enrollment_codes (
    code_sha256         TEXT PRIMARY KEY NOT NULL,
    suggested_worker_id TEXT,
    auto_approve        INTEGER NOT NULL DEFAULT 0 CHECK (auto_approve IN (0, 1)),
    expires_at_ms       INTEGER NOT NULL,
    consumed_at_ms      INTEGER,
    created_at_ms       INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS idempotency_keys (
    op            TEXT NOT NULL,
    caller        TEXT NOT NULL,
    key           TEXT NOT NULL,
    request_sha256 TEXT NOT NULL,
    response_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (op, caller, key)
);

CREATE INDEX IF NOT EXISTS idx_tasks_parent ON tasks(parent_task_id);
CREATE INDEX IF NOT EXISTS idx_tasks_status_created ON tasks(status, created_at_ms);
-- The claim and wakeup scans order queued Tasks by priority then FIFO arrival; this index
-- supplies `(priority DESC, created_at_ms ASC, id ASC)` for one status without sorting.
CREATE INDEX IF NOT EXISTS idx_tasks_queued_order
    ON tasks(status, priority DESC, created_at_ms, id);
CREATE INDEX IF NOT EXISTS idx_tasks_space ON tasks(space_id);
-- Readable handles are unique per Space only while the Task is non-terminal.
CREATE UNIQUE INDEX IF NOT EXISTS idx_tasks_space_active_handle
    ON tasks(space_id, handle)
    WHERE handle IS NOT NULL AND status NOT IN ('finished', 'failed', 'cancelled');
-- The global Task List and Snapshot page read newest first with no filter; this index
-- supplies their exact `(created_at_ms DESC, id DESC)` order without a temporary B-tree.
CREATE INDEX IF NOT EXISTS idx_tasks_created ON tasks(created_at_ms, id);
-- Owner-scoped Task List filters.
CREATE INDEX IF NOT EXISTS idx_tasks_owner ON tasks(owner_worker_id);
-- The periodic archival sweep touches only not-yet-archived terminal Tasks.
CREATE INDEX IF NOT EXISTS idx_tasks_archive_sweep ON tasks(terminal_at_ms)
    WHERE archived_at_ms IS NULL AND terminal_at_ms IS NOT NULL;
-- Reverse dependency lookups (a Task's direct dependents) need their own index.
CREATE INDEX IF NOT EXISTS idx_task_dependencies_depends_on ON task_dependencies(depends_on_task_id);
-- The retention sweep deletes idempotency keys by age.
CREATE INDEX IF NOT EXISTS idx_idempotency_keys_created ON idempotency_keys(created_at_ms);
-- Standalone Schedules: a Task Definition template with a next trigger time and optional
-- repeat interval. Due firing creates a normal Task transactionally with a durable
-- per-occurrence identity (`schedule_occurrences`), preventing duplicate Tasks for one
-- occurrence across restart or concurrent due scans.
CREATE TABLE IF NOT EXISTS schedules (
    id                    TEXT PRIMARY KEY NOT NULL,
    name                  TEXT NOT NULL,
    definition_json       TEXT NOT NULL,
    next_trigger_at_ms    INTEGER,
    repeat_every_seconds  INTEGER,
    enabled               INTEGER NOT NULL DEFAULT 1,
    created_by_worker_id  TEXT,
    created_at_ms         INTEGER NOT NULL,
    updated_at_ms         INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_schedules_due
    ON schedules(next_trigger_at_ms, id)
    WHERE enabled = 1 AND next_trigger_at_ms IS NOT NULL;

-- Durable per-occurrence identity: one Schedule occurrence instant can create at most one
-- Task. The Task ID and occurrence are written in the same transaction as the Task.
CREATE TABLE IF NOT EXISTS schedule_occurrences (
    schedule_id       TEXT NOT NULL REFERENCES schedules(id) ON DELETE CASCADE,
    occurrence_at_ms  INTEGER NOT NULL,
    task_id           TEXT NOT NULL REFERENCES tasks(id),
    created_at_ms     INTEGER NOT NULL,
    PRIMARY KEY (schedule_id, occurrence_at_ms)
);
-- The retention sweep deletes only abandoned receiving Artifacts, by age.
CREATE INDEX IF NOT EXISTS idx_task_artifacts_receiving ON task_artifacts(created_at_ms)
    WHERE confirmed_at_ms IS NULL;

CREATE TABLE task_archives (
    task_id           TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    storage_path      TEXT NOT NULL,
    compressed_length INTEGER NOT NULL,
    raw_length        INTEGER NOT NULL,
    raw_sha256        TEXT NOT NULL,
    confirmed_at_ms   INTEGER NOT NULL,
    updated_at_ms     INTEGER NOT NULL,
    pruned_at_ms      INTEGER
);
