# Hub Outbound Webhooks

The Hub can deliver Myrlet's unified high-signal notifications to operator-configured HTTP
endpoints. Entries may be declared statically in `hub.yaml` or created dynamically in SQLite
through the Admin HTTP/CLI surface. Static and dynamic webhooks share the **same notification
catalog, Standard Webhooks wire format, and in-memory push dispatcher** as dynamic Remote MCP
Events subscriptions ([Unified Notifications, MCP Events, and Shared Attention](mcp-events.md)).

> **Best-effort contract:** Webhooks are one-way wake-up hints ("something changed"). They
> grant no authority, never block Hub requests, and are **not guaranteed** to be delivered or
> to match the latest state when received. Receivers must read authoritative state from the
> [Hub API](hub-api.md) (or CLI / MCP tools) with their own credentials before acting.

## Configuration

**Dynamic CLI management is the recommended default path** for adding, testing, and rotating
webhooks without restarting the Hub. Dynamic entries are stored in the `webhooks` SQLite table
and managed through the Admin routes (`GET`/`POST /v1/webhooks`, `GET`/`PATCH`/`DELETE
/v1/webhooks/{id}`) or the flat CLI commands (`myrlet list webhooks`, `show webhook:<id>`,
`create webhook:<id>`, `update webhook:<id>`, `delete webhook:<id>`). A dynamic create, update,
or delete takes effect immediately in the unified dispatcher without restarting the Hub.

`webhooks` in [`hub/hub.yaml`](storage.md#hubyaml) remains available for immutable /
infrastructure-as-code deployments. Static entries are read at Hub startup only and are
read-only through the Admin API and CLI. Unknown `hub.yaml` keys and invalid entries fail Hub
startup.

Both static and dynamic entries use the same fields and validation rules:

| Field | Rule |
| --- | --- |
| `id` | Unique within `hub.yaml` or the dynamic table; `[a-z0-9][a-z0-9._-]*`, at most 64 chars. Immutable after creation. |
| `url` | Absolute `https://` URL, or `http://` only for a loopback host (`localhost`, `127.0.0.0/8`, `::1`). No embedded credentials. At most 2048 UTF-8 bytes. |
| `secret` | Optional Standard Webhooks signing secret (`whsec_<base64>` decoding to 24–64 bytes, or operator-chosen UTF-8 secret 1..=256 bytes). |
| `bearerToken` | Optional `Authorization: Bearer` token: 1..=512 UTF-8 bytes with no control characters, so CR/LF header injection is rejected. Sent automatically as `Authorization: Bearer <token>`; may be used alone or alongside `secret`. |
| `headers` | Optional map of up to **2** custom static HTTP headers (e.g., `X-API-Key`). Each header name matches `[A-Za-z0-9-]+` (1..=64 bytes, case-insensitively unique) and must not collide with reserved headers (`Host`, `Content-Type`, `Content-Length`, `Authorization`, `webhook-id`, `webhook-timestamp`, `webhook-signature`, `X-MCP-Subscription-Id`). Each value is 1..=512 UTF-8 bytes with no control characters. |
| `events` | Nonempty, duplicate-free list from [Events](#events). |
| `spaceId` / `taskId` / `workerId` | Optional scope filters limiting which notifications match this entry. |
| `enabled` | Optional boolean, default `true`. A disabled entry is validated and receives no automatic deliveries; an explicit connectivity test may still target it. |

For a dynamic `PATCH`, omitted fields stay unchanged, and an explicit JSON `null` clears an
optional filter (`spaceId`/`taskId`/`workerId`), secret (`secret`/`bearerToken`), or custom
header map (`headers`). A non-null `headers` object replaces the stored custom header map. The
CLI exposes the same operations as `--clear-space`, `--clear-task-id`, `--clear-worker-id`,
`--clear-secret`, `--clear-bearer-token`, `--clear-header <Name>`, and `--clear-headers`, and
reads secret or custom header values only from standard input through `--secret-stdin`,
`--bearer-token-stdin`, or `--header-stdin <Name>` (at most one `*-stdin` flag per invocation;
run `update webhook:<id>` to add a second secret or header). Secrets and custom header values
are never command arguments, logged, or rendered.

Static `secret`, `bearerToken`, and `headers` values come from `hub.yaml`. Dynamic signing
secrets, bearer tokens, and custom static header maps are sealed in SQLite with AES-256-GCM
under the existing Hub-local `$MYRLET_HOME/hub/mcp-events.key` master key. None of these values
are ever logged, returned by any Hub route (including `/v1/health`), or included in a delivery
receipt; Admin responses expose only `hasSecret`, `hasBearerToken`, and `headerNames` (sorted
custom header names) and render `<redacted>` in diagnostics. Bounds are listed under
[Fixed constants](storage.md#fixed-constants).

### Static and dynamic conflict rules

- Static `hub.yaml` entries are read-only through the Admin API and CLI. `PATCH` or `DELETE`
  for an id that exists in `hub.yaml` returns `409 WebhookStaticConflict`.
- Creating a dynamic entry whose id matches a static `hub.yaml` entry returns
  `409 WebhookStaticConflict`; a duplicate dynamic id returns `409 WebhookExists`.
- If an operator later adds a `hub.yaml` entry whose id already exists in SQLite, the static
  entry takes precedence for listing, explicit testing, and automatic dispatch. Removing the
  static entry and restarting the Hub restores the dynamic row.
- Missing dynamic ids on `GET`/`PATCH`/`DELETE` return `404 NotFound`; malformed ids return
  `400 InvalidInput`.
- Every Admin projection includes `source` (`static` or `dynamic`); static entries report
  `createdAtMs`/`updatedAtMs` as `null`, while dynamic entries carry their stored timestamps.

The complete Admin route and DTO contract lives in
[Hub API — Admin Control Plane](hub-api.md#admin-control-plane-authorization-bearer).

Example static configuration:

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

Dynamic example (recommended):

```sh
printf '%s\n' "$SIGNING_SECRET" | myrlet create webhook:ops-dynamic \
  --url https://hooks.example.com/myrlet \
  --event task.failed --event task.finished \
  --secret-stdin --test
printf '%s\n' "$API_KEY" | myrlet update webhook:ops-dynamic --header-stdin X-API-Key
myrlet delete webhook:ops-dynamic
```

## Events

Static and dynamic webhooks subscribe to the same six high-signal notifications defined in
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

Static `hub.yaml` webhooks, dynamic SQLite webhooks, and dynamic Remote MCP subscriptions share
one in-memory Standard Webhooks dispatcher:

- **Request:** `POST` to the configured `url` with `Content-Type: application/json` and the
  unified Standard Webhooks body:
  `{"eventId","name","timestamp","data","cursor":null}` (capped at 256 KiB).
- **Headers (Standard Webhooks):**
  - `webhook-id`: the occurrence `eventId` (`evt_` + 32 lowercase hex chars), reused across
    retries so receivers can deduplicate.
  - `webhook-timestamp`: Unix timestamp in seconds for the current attempt.
  - `Authorization`: for a static or dynamic webhook with a `bearerToken`,
    `Bearer <token>` sent on every attempt.
  - Custom static headers: any configured `headers` entries (at most 2) sent on every attempt;
    never forwarded to redirects.
  - `webhook-signature`: when a `secret` is configured, `v1,<base64>` computed as
    HMAC-SHA256 over `"<eventId>.<timestamp>.<exact raw body bytes>"`. A webhook without a
    `secret` omits `webhook-signature`.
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

A disabled webhook receives no automatic deliveries. Dynamic webhook changes are read for each
occurrence so a create, update, enable/disable, or delete takes effect immediately without a Hub
restart; a static id still takes precedence over a same-id SQLite row.

Delivery is asynchronous, best-effort, and unordered: nothing is persisted to SQLite across a
Hub restart, a stopped dispatcher does not drain pending retries, and there is no dead-letter
store or replay API. Receivers that require completeness must reconcile against the Hub API.

## Connectivity test

`myrlet webhook test <id>` (`POST /v1/webhooks/{id}/test`, Admin only) sends one
`webhook.test` notification synchronously to the named static `hub.yaml` or dynamic SQLite
webhook using the same Standard Webhooks body, headers, optional `Authorization: Bearer`
header, optional custom static headers, optional `webhook-signature`, 10 s timeout, and
transport policy. It is allowed for a disabled entry, makes exactly one attempt with no
retries, and bypasses the background queue and in-flight budget. Passing `--test` to
`myrlet create webhook:<id>` runs this connectivity test immediately after creation and prints
both the created webhook record and the test result in one step.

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

The Hub keeps the most recent 50 completed push deliveries (across static webhooks, dynamic
webhooks, explicit connectivity tests, and dynamic MCP subscriptions) in a bounded in-memory
ring in completion order. The ring is cleared on Hub restart and has no durable storage. An
occurrence dropped before any attempt (full queue) records no receipt.

Each `WebhookDeliveryReceipt` carries only metadata and a coarse failure reason:

| Field | Meaning |
| --- | --- |
| `eventId` | Occurrence `evt_…` id reused across retries. |
| `webhookId` | Configured static or dynamic webhook id, or dynamic MCP subscription id. |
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

Out of scope: a Web UI editor for managing webhooks, editing static `hub.yaml` webhook entries
through the Admin API/CLI, durable delivery queues, and inbound webhook triggers.
