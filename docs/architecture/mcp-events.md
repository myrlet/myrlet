# Unified Notifications, MCP Events, and Shared Attention

Myrlet exposes one unified, **best-effort notification model** across all four client
surfaces: **Web UI**, **CLI Watch**, **MCP** (Remote Streamable HTTP and local stdio), and
**Outbound Webhooks**.

> **Core notification principle:** Every notification is a lightweight wake-up hint ("something
> changed") carrying minimal pointer metadata (IDs, timestamps, event name). Delivery is
> **not guaranteed** and payloads are **not guaranteed** to match the latest authoritative
> state when received. Consumers decide whether to call the Hub API, CLI, or MCP read tools to
> fetch authoritative state before acting.

Myrlet intentionally avoids a durable delivery outbox, lease state machine, replay log, or
general message bus. Keeping notifications lightweight and best-effort prevents over-engineering
and preserves the single authoritative read boundary defined in
[Myrlet Architecture](README.md).

## Boundary and layers

All four surfaces consume one shared notification catalog and one shared in-memory signal
stream:

```text
Authoritative Store post-commit / Hub connection presence transition
        -> Unified EventBroadcaster (in-memory ring 2,000 + broadcast, seq + epoch)
            ├── Web UI        (GET /v1/events SSE resume + cache refresh + lightweight alerts)
            ├── CLI Watch     (GET /v1/events SSE wake + authoritative paginated reads)
            ├── MCP Live      (GET /mcp SSE & stdio `myrlet mcp` -> standard `notifications/message`)
            └── Push Webhooks (single in-memory Standard Webhooks dispatcher)
                    ├── Static `hub.yaml` entries (operator-managed, read-only)
                    ├── Dynamic SQLite webhooks (Admin CRUD via HTTP/CLI)
                    └── Dynamic Remote MCP `events/*` subscriptions (SQLite table)
```

`WatchDecision` remains the output of a blocking `watch` or `myrlet_watch_attention` call.
Push deliveries and live MCP notifications use the unified notification schema below and never
emit Watch-only fields such as timeouts, remaining targets, or Watch cursors.

## Shared notification catalog

All six high-signal notifications are shared across Web UI, CLI Watch, MCP, and Outbound
Webhooks. High-frequency Activity, Progress, and Result updates are never part of this catalog.

| Notification | Source boundary (post-commit / presence) | Filters | Minimal `data` |
| --- | --- | --- | --- |
| `inbox.attention_required` | Inbox or Space Chat commit when `is_inbox_attention` is true. At most one notification per message, even when it carries a decision. | `space_id` and/or `task_id` | `message_id`, `space_id`, `task_id`, `attention_kind` (`unread_message` \| `decision_request`) |
| `chat.owner_mentioned` | Space Chat commit when `mentions_owner_or_admin` is true. A Task-sender mention that also enters the Inbox may emit both `chat.owner_mentioned` and `inbox.attention_required`. | `space_id`, optional `task_id` | `message_id`, `space_id`, nullable `task_id`, `mentions` |
| `task.failed` | Task lifecycle commit on the first transition into terminal `failed`. Duplicate reports emit nothing. | `space_id` and/or `task_id` | `space_id`, `task_id`, `failed_at`, `failure_category` |
| `task.finished` | Task lifecycle commit on the authoritative `Finish` transition into terminal `finished`. | `space_id` and/or `task_id` | `space_id`, `task_id`, `finished_at` |
| `worker.pending_approval` | Worker pairing commit for a non-revoked Worker with `pending` approval. Replays emit nothing. | optional `worker_id` | `worker_id` |
| `worker.offline` | Hub WSS connection close after confirming no replacement connection owns the Worker. Graceful Hub shutdown suppresses it. | optional `worker_id` | `worker_id`, `offline_at` |

`task.*` notifications always carry a non-null `task_id`. Payloads never contain Markdown
bodies, prompts, logs, failure diagnostics, credentials, or synthetic URLs.

Because `worker.offline` is a best-effort connection-layer hint, it is emitted directly from
the Hub's current-connection close path without requiring a separate SQLite presence table. If
the Hub crashes abruptly, no synthetic offline notification is fabricated on restart; callers
reconcile via authoritative Worker reads.

## Live MCP notifications (`notifications/message`)

To maximize compatibility with standard MCP clients, both Remote MCP and local stdio MCP
deliver live notifications using the standard MCP **`notifications/message`** JSON-RPC
notification rather than a custom protocol method:

- **Remote MCP (`GET /mcp`)**: When `mcp.enabled` is true, an authenticated OAuth or opted-in
  API bearer (including `readonly`) may open `GET /mcp` (Streamable HTTP SSE) to receive live `notifications/message`
  frames mapped from the shared `EventBroadcaster`. Stream authorization is revalidated on the
  60-second tick and before authority-affecting signals; a failed check closes the stream.
- **Local stdio (`myrlet mcp`)**: An online stdio MCP session with global read access may
  subscribe to the Hub's `/v1/events` stream and emit matching high-signal hints as standard
  `notifications/message` frames on `stdout` without blocking concurrent tool calls.
- **Frame shape**: Standard `notifications/message` params carry `level: "info"`,
  `logger: "myrlet"`, and `data` containing `{ eventId, name, timestamp, data }` (plus
  `resyncRequired: true` when an underlying stream gap occurred).
- **Capability negotiation**: Both transports advertise the standard `logging: {}` capability
  in `initialize` for non-Worker callers that receive `notifications/message`; Worker-only
  Remote MCP callers advertise neither `logging` nor `events`.
- **Tool fallback (`myrlet_watch_attention`)**: Clients that do not consume live notifications
  can call `myrlet_watch_attention`. Both local stdio and Remote MCP share the same paginated
  authoritative attention query and wake immediately on matching `EventBroadcaster` hints, so
  bursts beyond a single page are never silently skipped. Remote MCP bounds each call by fixed
  page, match, and serialized-byte budgets; a scan that stops early returns its proven matches
  plus an opaque `continuation` cursor, and the next call with that cursor resumes in order
  without advancing unvisited baselines. Local stdio uses the CLI polling walk and rejects
  `continuation`. Resumed Inbox and Space Chat walks filter non-attention rows as each page
  arrives and bound each scan batch by fixed page, inspected-record, retained-match, and
  approximately retained-byte limits. A no-match batch yields to the outer poll loop with its
  pagination cursor intact; a budgeted batch with confirmed matches holds the notification
  cursor before unvisited work instead of skipping it.
- **Bounded owner reconciliation scans**: `myrlet_owner_brief` reads Document pointers through
  the metadata-only projection, filters pending Inbox decisions and Space Chat Owner mentions
  as each page arrives, and bounds each scan by fixed page, inspected-record, retained-record,
  approximate-byte, and elapsed-time limits; the Space Chat scan also bounds distinct Spaces.
  When a bound stops a scan, the brief reports an independent `*Truncated` flag and opaque
  `*NextCursor` continuation for that source. Resuming with the cursor continues older rows
  without treating an omitted page as empty state. A repeated Hub page cursor ends truncation
  with a null continuation instead of restarting the scan.

## Remote MCP Events subscriptions (`events/*`)

For stateless cloud bots that cannot hold an open SSE/stdio connection, Remote MCP `POST /mcp`
exposes webhook subscriptions through `events/list`, `events/subscribe`, and
`events/unsubscribe`:

- **Principals**: OAuth subjects and opted-in `admin` or `owner` API bearers may use all three methods. Opted-in `readonly` can only list definitions. Worker bearers cannot use these methods. The tool mode does not grant or deny subscriptions.
- **`events/list`** returns `{ events }` (definitions, not active subscriptions). Omit `cursor` or pass `null`.
- **`events/subscribe`** takes `name`, filter `arguments`, and `delivery` with `mode: "webhook"`, `url` and a required signing `secret`. Non-null `cursor` and `maxAgeMs` are unsupported. Omitted or null `ttlMs` uses the finite default; negative values are invalid. The response is `{ id, refreshBefore, cursor: null, truncated: false }`.
- **`events/unsubscribe`** takes the same `name`, `arguments` and `delivery.url` (optional `delivery.mode: "webhook"`), not a subscription ID or secret. It returns `{}`. See the [wire types](../../crates/protocol/src/events/wire.rs) and [event errors](../../crates/protocol/src/events/mod.rs) for invalid filters, unsupported options and callback failures.
- **Deterministic identity & TTL**: Subscription identity is derived from principal, callback
  URL, event name, and canonical filter arguments (secret and expiry excluded). Default TTL is
  24 hours (clamped 60 s to 7 days), returned as `refreshBefore`. No automatic renewal.
- **Active subscription bounds**: Active subscriptions are capped globally and per principal by
  the fixed [storage bounds](storage.md#fixed-constants). A new or reactivated identity over
  either cap fails before callback verification with JSON-RPC `ResourceExhausted` (`-32013`),
  `data: { limit: "subscriptions", max }`; refreshing an already-active identity remains allowed.
- **Callback verification capacity**: DNS/HTTPS callback verification uses the dedicated fixed
  [verification pool](storage.md#fixed-constants), separate from shared command permits. A full
  pool fails before callback work with JSON-RPC `ResourceExhausted` (`-32013`),
  `data: { limit: "event_verifications", max }`. Pre-verification validation, visibility and
  quota checks, plus post-verification authority revalidation and subscription commit, still
  borrow command permits.
- **Single persistence table**: Only active/recent dynamic subscription metadata lives in
  SQLite (`mcp_event_subscriptions`) so Hub restarts do not force cloud bots to re-subscribe.
  Delivery attempts are **not** persisted to SQLite; there is no `mcp_event_deliveries` table,
  no delivery lease state machine, and no replay cursor (`cursor: null`, `truncated: false`).
- **Signing key storage**: Dynamic `whsec_` signing secrets are sealed with AES-256-GCM under
  `$MYRLET_HOME/hub/mcp-events.key` (`0600`), excluded from CLI output, exports, and backups
  ([Storage](storage.md#backup-archive-and-space-export)). The same Hub-local key seals dynamic
  outbound webhook signing secrets bearer tokens and custom headers.
- **Admin subscription management**: Admin principals can read the sanitized dynamic
  subscription list (`GET /v1/event-subscriptions`) and revoke one subscription by id
  (`DELETE /v1/event-subscriptions/{id}`; CLI `myrlet list event-subscriptions` and
  `myrlet delete event-subscription:<id>`). The projection carries only `id`, `principalKind`,
  `principalId`, `eventName`, `filter`, `callbackUrl`, `expiresAtMs`, and `revokedAtMs`; it
  never exposes the sealed signing key. Revocation stamps `revokedAtMs` and suppresses pending
  deliveries; the row is retained. Exact wire shapes are owned by
  [Hub API](hub-api.md#admin-control-plane-authorization-bearer).

## Unified Standard Webhooks push dispatcher

Static `hub.yaml` entries, dynamic SQLite webhooks ([Hub Outbound Webhooks](webhooks.md)), and
dynamic Remote MCP `events/*` subscriptions share **one in-memory Standard Webhooks
dispatcher**:

- **Wire format**: Every push delivery uses the Standard Webhooks headers (`webhook-id`,
  `webhook-timestamp`, `webhook-signature: v1,<base64 HMAC-SHA256("<eventId>.<timestamp>.<body>")>`
  when a signing secret is configured, plus `X-MCP-Subscription-Id` for dynamic MCP
  subscriptions) and the unified JSON body:

```json
{
  "eventId": "evt_...",
  "name": "task.failed",
  "timestamp": "2026-12-21T00:00:00Z",
  "data": {
    "space_id": "SPACE",
    "task_id": "TASK",
    "failed_at": "2026-12-21T00:00:00Z",
    "failure_category": "terminated"
  },
  "cursor": null,
  "onboardingHint": "Before acting, read prompt:hub, prompt:space:SPACE, doc:space:SPACE:memory, and doc:space:SPACE:board."
}
```

- **Onboarding hint**: Every outbound webhook body carries the additive top-level
  `onboardingHint` string. It always points to `prompt:hub`; when the event data includes
  `space_id`, it also names that Space's `prompt:space:<id>`, `doc:space:<id>:memory`, and
  `doc:space:<id>:board`. Events without a Space and `webhook.test` use the `prompt:hub`-only
  form. Existing top-level and `data` fields are unchanged.
- **Trust profiles**:
  - *Dynamic MCP subscriptions (`remote_mcp`)*: Require absolute `https://` URLs with no
    embedded credentials or fragments, DNS resolution rejecting non-public addresses with IP
    pinning, no redirects or environment proxies, a single-use signed verification challenge
    before activation, and a `whsec_` Base64 secret (24–64 decoded bytes).
  - *Static `hub.yaml` entries (`static_operator`)*: Operator-managed read-only
    configuration allowing `https://` or loopback `http://`, no challenge handshake, and
    optional signing secret or bearer token.
  - *Dynamic Admin webhooks (`admin_webhook`)*: Admin-managed SQLite entries with the same URL
    validation and optional signing secret/bearer token as static entries, no challenge
    handshake, and immediate effect on the shared dispatcher without restart.
- **Lightweight dispatch & non-starving retries**:
  - See [fixed bounds](storage.md#fixed-constants) for queue capacity, concurrency, attempt timeout and retry delays.
  - **Concurrency slot release**: The dispatcher releases its in-flight permit immediately
    after each HTTP attempt completes and schedules retries on a background timer, so a slow or
    failing receiver never starves healthy receivers.
  - `2xx` succeeds; `408`, `425`, `429`, `5xx`, timeouts, and transport errors retry; `3xx`,
    `410`, `413`, and other `4xx` fail immediately without retrying.
  - Before sending a dynamic subscription delivery, the Hub checks only that the subscription
    is still active/unexpired and the owning principal remains authorized; it does not
    re-parse bodies or run extra per-attempt resource-visibility SQL queries.
  - Delivery is best-effort and in-memory: queued or retrying deliveries are dropped on Hub
    restart. The Hub retains the most recent 50 completed delivery receipts in memory
    ([Delivery receipts](webhooks.md#delivery-receipts)).

## Mandatory caller & prompt disclosure

Because notifications are explicitly best-effort and may be dropped, delayed, duplicated, or
superseded by newer state, every Agent-facing entrypoint MUST disclose this contract to callers:

- **MCP `initialize` `instructions`** (both Remote MCP and local `myrlet mcp`) MUST state that
  notifications, webhooks, and `watch` wakes are best-effort hints and that callers must read
  authoritative state (such as `myrlet_owner_brief`, `myrlet_show_task`, or `myrlet_list_tasks`)
  before taking action.
- **Agent Skills and Owner prompts** (`skills/myrlet/SKILL.md` and
  [Agent Integration](../guides/agent-integration.md)) MUST instruct Owner Agents never to
  treat a notification payload as guaranteed or current state, and to pair stateless webhook
  wake-ups with periodic authoritative reconciliation.
