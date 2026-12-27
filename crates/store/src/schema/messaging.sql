CREATE TABLE IF NOT EXISTS messages (
    id               TEXT PRIMARY KEY NOT NULL,
    space_id         TEXT NOT NULL REFERENCES spaces(id) ON DELETE CASCADE,
    sender_kind      TEXT NOT NULL CHECK (sender_kind IN ('task', 'owner', 'admin')),
    sender_worker_id TEXT REFERENCES workers(worker_id),
    task_id          TEXT REFERENCES tasks(id),
    markdown         TEXT NOT NULL,
    decision_json    TEXT,
    mentions_json    TEXT NOT NULL DEFAULT '[]',
    deliveries_json  TEXT NOT NULL DEFAULT '[]',
    in_inbox         INTEGER NOT NULL DEFAULT 0 CHECK (in_inbox IN (0, 1)),
    visibility       TEXT NOT NULL DEFAULT 'space' CHECK (visibility IN ('space', 'inbox_only')),
    created_at_ms    INTEGER NOT NULL,
    read_at_ms       INTEGER,
    withdrawn_at_ms  INTEGER,
    CHECK (
        (sender_kind = 'task' AND task_id IS NOT NULL AND sender_worker_id IS NOT NULL)
        OR (sender_kind = 'owner' AND task_id IS NULL AND sender_worker_id IS NOT NULL)
        OR (sender_kind = 'admin' AND task_id IS NULL AND sender_worker_id IS NULL)
    )
);

CREATE INDEX IF NOT EXISTS idx_messages_space
    ON messages(space_id, created_at_ms, id) WHERE visibility = 'space';
CREATE INDEX IF NOT EXISTS idx_messages_inbox
    ON messages(created_at_ms, id) WHERE in_inbox = 1;
CREATE INDEX IF NOT EXISTS idx_messages_sender
    ON messages(sender_worker_id, created_at_ms, id);
CREATE INDEX IF NOT EXISTS idx_messages_task
    ON messages(task_id, created_at_ms, id);

CREATE TABLE inbox_answers (
    message_id          TEXT PRIMARY KEY NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    choice_id           TEXT,
    text                TEXT,
    responder_kind      TEXT NOT NULL CHECK (responder_kind IN ('admin', 'worker')),
    responder_worker_id TEXT REFERENCES workers(worker_id),
    answered_at_ms      INTEGER NOT NULL,
    append_json         TEXT NOT NULL,
    CHECK ((choice_id IS NOT NULL) + (text IS NOT NULL) = 1),
    CHECK (
        (responder_kind = 'admin' AND responder_worker_id IS NULL)
        OR (responder_kind = 'worker' AND responder_worker_id IS NOT NULL)
    )
);

-- Remote MCP Events subscriptions (`mcp-events.md`). The subscription row owns the
-- encrypted Standard Webhooks signing key; delivery attempts stay in memory.
CREATE TABLE IF NOT EXISTS mcp_event_subscriptions (
    id                TEXT PRIMARY KEY NOT NULL,
    principal_kind    TEXT NOT NULL CHECK (principal_kind IN ('admin', 'oauth')),
    principal_id      TEXT NOT NULL,
    event_name        TEXT NOT NULL,
    filter_json       TEXT NOT NULL,
    callback_url      TEXT NOT NULL,
    secret_nonce      BLOB NOT NULL,
    secret_ciphertext BLOB NOT NULL,
    secret_version    INTEGER NOT NULL DEFAULT 1 CHECK (secret_version >= 1),
    created_at_ms     INTEGER NOT NULL,
    updated_at_ms     INTEGER NOT NULL,
    expires_at_ms     INTEGER NOT NULL,
    revoked_at_ms     INTEGER
);

CREATE INDEX IF NOT EXISTS idx_mcp_event_subscriptions_event
    ON mcp_event_subscriptions(event_name)
    WHERE revoked_at_ms IS NULL;
CREATE INDEX IF NOT EXISTS idx_mcp_event_subscriptions_principal
    ON mcp_event_subscriptions(principal_kind, principal_id);

-- Dynamic outbound webhook definitions (`webhooks.md`). Static `hub.yaml` webhooks stay in
-- configuration; only SQLite-managed entries live here. Secret and bearer material are
-- sealed with the shared Hub-local AES-256-GCM master key.
CREATE TABLE IF NOT EXISTS webhooks (
    id                 TEXT PRIMARY KEY NOT NULL,
    url                TEXT NOT NULL,
    events_json        TEXT NOT NULL,
    space_id           TEXT,
    task_id            TEXT,
    worker_id          TEXT,
    enabled            INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    secret_nonce       BLOB,
    secret_ciphertext  BLOB,
    bearer_nonce       BLOB,
    bearer_ciphertext  BLOB,
    headers_nonce      BLOB,
    headers_ciphertext BLOB,
    created_at_ms      INTEGER NOT NULL,
    updated_at_ms      INTEGER NOT NULL
);
