# Hub Outbound Webhooks

The Hub can deliver Myrlet's unified high-signal notifications to operator-configured HTTP
endpoints declared statically in `hub.yaml`. Static webhooks share the **same notification
catalog, Standard Webhooks wire format, and in-memory push dispatcher** as dynamic Remote MCP
Events subscriptions ([Unified Notifications, MCP Events, and Shared Attention](mcp-events.md)).

> **Best-effort contract:** Webhooks are one-way wake-up hints ("something changed"). They
> grant no authority, never block Hub requests, and are **not guaranteed** to be delivered or
> to match the latest state when received. Receivers must read authoritative state from the
> [Hub API](hub-api.md) (or CLI / MCP tools) with their own credentials before acting.

## Configuration

`webhooks` is an optional list in [`hub/hub.yaml`](storage.md#hubyaml). It is read at Hub
startup only; there is no runtime reload, no HTTP CRUD route, and no Web UI editor. Unknown
keys and invalid entries fail Hub startup.

| Field | Rule |
| --- | --- |
| `id` | Unique within the file; `[a-z0-9][a-z0-9._-]*`, at most 64 chars. |
| `url` | Absolute `https://` URL, or `http://` only for a loopback host (`localhost`, `127.0.0.0/8`, `::1`). No embedded credentials. At most 2048 UTF-8 bytes. |
| `secret` | Optional Standard Webhooks signing secret (`whsec_<base64>` decoding to 24–64 bytes, or operator-chosen UTF-8 secret 1..=256 bytes). |
| `bearerToken` | Optional static-webhook `Authorization: Bearer` token: 1..=512 UTF-8 bytes with no control characters, so CR/LF header injection is rejected. Sent automatically as `Authorization: Bearer <token>`; may be used alone or alongside `secret`. |
| `events` | Nonempty, duplicate-free list from [Events](#events). |
| `spaceId` / `taskId` / `workerId` | Optional scope filters limiting which notifications match this entry. |
| `enabled` | Optional boolean, default `true`. A disabled entry is validated and receives no automatic deliveries; an explicit connectivity test may still target it. |

The `secret` and `bearerToken` are never logged, never returned by any Hub route (including
`/v1/health`) or delivery receipt, and are rendered as `<redacted>` in diagnostic output. Bounds
are listed under [Fixed constants](storage.md#fixed-constants).

Example:

```yaml
webhooks:
  - id: ops-alerts
    url: https://hooks.example.com/myrlet
    secret: whsec_replace_with_base64_key
    bearerToken: replace-with-your-bearer-token
    events: [task.failed, task.finished, inbox.attention_required, chat.owner_mentioned, worker.offline, worker.pending_approval]
  - id: local-test
    url: http://127.0.0.1:9000/hook
    events: [inbox.attention_required]
```

## Events

Static webhooks subscribe to the same six high-signal notifications defined in
[Unified Notifications — Shared notification catalog](mcp-events.md#shared-notification-catalog),
plus the test-only `webhook.test` event:

| Event | Raised when | Minimal `data` fields |
| --- | --- | --- |
| `inbox.attention_required` | A new unread Inbox message or pending decision request is committed. | `message_id`, `space_id`, `task_id`, `attention_kind` |
| `chat.owner_mentioned` | A Space Chat message explicitly mentions `@owner` or `@admin`. | `message_id`, `space_id`, `task_id` (nullable), `mentions` |
| `task.failed` | A Task enters terminal `failed` for the first time. | `space_id`, `task_id`, `failed_at`, `failure_category` |
| `task.finished` | A Task enters terminal `finished` through its authoritative Finish report. | `space_id`, `task_id`, `finished_at` |
| `worker.offline` | A Worker's current connection ends without a replacement connection (suppressed on graceful Hub shutdown). | `worker_id`, `offline_at` |
| `worker.pending_approval` | Pairing stores a Worker requiring Admin approval. | `worker_id` |
| `webhook.test` | An Admin runs the explicit connectivity test for one webhook. | `{}` |

High-frequency Activity, Progress, and Result updates are never webhook events. `webhook.test`
is test-only and is rejected in `events` lists. An idempotent replay of a creating request
commits nothing new and raises no notification.

## Delivery

Static webhooks and dynamic Remote MCP subscriptions share one in-memory Standard Webhooks
dispatcher:

- **Request:** `POST` to the configured `url` with `Content-Type: application/json` and the
  unified Standard Webhooks body:
  `{"eventId","name","timestamp","data","cursor":null}` (capped at 256 KiB).
- **Headers (Standard Webhooks):**
  - `webhook-id`: the occurrence `eventId` (`evt_` + 32 lowercase hex chars), reused across
    retries so receivers can deduplicate.
  - `webhook-timestamp`: Unix timestamp in seconds for the current attempt.
  - `Authorization`: for a static webhook with a `bearerToken`, `Bearer <token>` sent on every
    attempt.
  - `webhook-signature`: when a `secret` is configured, `v1,<base64>` computed as
    HMAC-SHA256 over `"<eventId>.<timestamp>.<exact raw body bytes>"`. A static webhook
    without a `secret` omits `webhook-signature`.
- **Success and retries:** Any `2xx` response within the 10 s per-attempt timeout succeeds.
  Timeouts, transport errors, `408`, `425`, `429`, and `5xx` are retried after 1 s, 5 s, and
  15 s (four attempts total); `3xx`, `410`, `413`, and other `4xx` fail immediately without
  retrying. The dispatcher releases its in-flight concurrency permit immediately after each
  attempt finishes (before any retry backoff delay), so a slow or failing receiver never
  starves healthy webhooks.
- **Transport policy:** Verified TLS, environment proxy variables ignored, redirects never
  followed; a configured `Authorization` bearer header is never forwarded to a redirect target.
- **Failure and bounds:** The in-memory queue holds 256 occurrences and at most 8 HTTP attempts
  run concurrently. When full or after the final attempt fails, the notification is dropped
  with one structured warning (never logging the secret, bearer token, or URL).

Delivery is asynchronous, best-effort, and unordered: nothing is persisted to SQLite across a
Hub restart, a stopped dispatcher does not drain pending retries, and there is no dead-letter
store or replay API. Receivers that require completeness must reconcile against the Hub API.

## Connectivity test

`myrlet webhook test <id>` (`POST /v1/webhooks/{id}/test`, Admin only) sends one
`webhook.test` notification synchronously to the named configured webhook using the same
Standard Webhooks body, headers, optional `Authorization: Bearer` header, optional
`webhook-signature`, 10 s timeout, and transport policy. It is allowed for a disabled entry,
makes exactly one attempt with no retries, and bypasses the background queue and in-flight
budget.

The response is `200` with `{ webhookId, eventId, statusCode, latencyMs, error }`:

| Field | Meaning |
| --- | --- |
| `webhookId` | Configured webhook id named by the test. |
| `eventId` | Fresh `evt_…` identifier for this test occurrence. |
| `statusCode` | Target HTTP status code, or `null` when no HTTP response was received. |
| `latencyMs` | Elapsed wall-clock milliseconds of the single attempt. |
| `error` | `null` on a 2xx target response; otherwise one of `non-2xx response`, `redirect refused`, `timed out`, or `request failed`. |

A target failure is reported in this `200` body, never as a Hub error. A malformed webhook id
is `400 InvalidInput`, an unconfigured id is `404 NotFound`, and authentication or tier
failures use `401` / `403`. Each explicit test also records one receipt under
[Delivery receipts](#delivery-receipts).

## Delivery receipts

The Hub keeps the most recent 50 completed push deliveries (across static webhooks, explicit
connectivity tests, and dynamic MCP subscriptions) in a bounded in-memory ring in completion
order. The ring is cleared on Hub restart and has no durable storage. An occurrence dropped
before any attempt (full queue) records no receipt.

Each `WebhookDeliveryReceipt` carries only metadata and a coarse failure reason:

| Field | Meaning |
| --- | --- |
| `eventId` | Occurrence `evt_…` id reused across retries. |
| `webhookId` | Configured static webhook id or dynamic MCP subscription id. |
| `eventType` | Notification name (`task.failed`, …, or `webhook.test`). |
| `statusCode` | Final attempt's HTTP status code, or `null` when no response was received. |
| `attempts` | Attempts made: 1–4 for automatic delivery, 1 for an explicit test. |
| `latencyMs` | Wall-clock milliseconds from the first attempt start through completion. |
| `timestampMs` | Completion time in Unix milliseconds. |
| `error` | `null` on a 2xx outcome; otherwise the coarse reason from the final attempt. |

A receipt never contains a signing secret, bearer token, request body, target URL, or response
body. Admin reads `GET /v1/webhook-deliveries` (CLI: `myrlet list webhook-deliveries`) to get
`{ deliveries: [...] }` ordered newest first. There is no pagination, filtering, clearing
operation, or replay API.

Out of scope: a Web UI editor for managing webhooks, CLI CRUD for static webhook entries,
durable delivery queues, and inbound webhook triggers.
