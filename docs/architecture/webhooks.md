# Hub Outbound Webhooks

The Hub delivers a small fixed set of **high-signal events** to operator-configured HTTP
endpoints declared in `hub.yaml`. Webhooks are a one-way notification channel: they grant no
authority, never block a Hub request, and are best-effort. Authoritative state stays in the
[Hub API](hub-api.md); receivers read it with their own credentials.

## Configuration

`webhooks` is an optional list in [`hub/hub.yaml`](storage.md#hubyaml). It is read at Hub
startup only; there is no runtime reload, no HTTP CRUD route, and no Web UI. Unknown keys and
invalid entries fail Hub startup.

| Field | Rule |
| --- | --- |
| `id` | Unique within the file; `[a-z0-9][a-z0-9._-]*`, at most 64 chars. |
| `url` | Absolute `https://` URL, or `http://` only for a loopback host (`localhost`, `127.0.0.0/8`, `::1`). No embedded credentials. At most 2048 UTF-8 bytes. |
| `secret` | Optional HMAC-SHA256 signing secret, 1..=256 UTF-8 bytes. |
| `events` | Nonempty, duplicate-free subscription list from [Events](#events). |
| `enabled` | Optional boolean, default `true`. A disabled entry is validated and receives no automatic event deliveries; an explicit connectivity test may still target it. |

The `secret` is never logged, never returned by any Hub route (including `/v1/health`), and is
rendered as `<redacted>` in diagnostic output. Bounds are listed under
[Fixed constants](storage.md#fixed-constants).

Example:

```yaml
webhooks:
  - id: ops-alerts
    url: https://hooks.example.com/myrlet
    secret: an-operator-chosen-signing-secret
    events: [task.failed, worker.offline, worker.pending_approval]
  - id: local-test
    url: http://127.0.0.1:9000/hook
    events: [inbox.decision_created]
```

## Events

Only these events exist; high-frequency Activity, Progress, and Result updates are never
webhook events.

| Event | Raised when | `data` fields |
| --- | --- | --- |
| `task.failed` | A Task settles abnormally (`terminated`) and enters terminal `failed`, through either the settlement or the confirming Finish report. | `taskId` |
| `inbox.decision_created` | An Inbox-visible message carrying a decision is committed. | `messageId`, `taskId`, `senderWorkerId`, `intent` (`"decision"`) |
| `inbox.message_created` | Any new Inbox-visible message is committed: `POST /v1/inbox`, or a Space Chat message that enters the Inbox. | `messageId`, `taskId`, `senderWorkerId`, `intent` (`"decision"` or `"notice"`) |
| `chat.owner_mentioned` | A Space Chat message explicitly mentions `@owner` or `@admin` (a Task sender's mention also enters the Inbox; a standalone Owner/Admin mention records the `attention` outcome). | `messageId`, `spaceId`, `senderKind`, `senderWorkerId`, `taskId`, `intent` |
| `worker.offline` | A Worker's current connection ends without a replacement connection. A graceful Hub shutdown disconnects Workers without raising it. | `workerId` |
| `worker.pending_approval` | Pairing stores a Worker requiring Admin approval. | `workerId` |
| `webhook.test` | An Admin runs the explicit connectivity test for one webhook. | `{}` |

`webhook.test` is test-only and is never accepted in a webhook's `events` subscription list.
An idempotent replay of the creating request commits nothing new and raises no event. For
subscribed events, each committed occurrence raises the event once regardless of how many
webhooks subscribe; `webhook.test` is sent only to the one explicitly tested webhook.

## Delivery

`notify` appends the occurrence to a bounded in-memory queue and returns immediately, so the
Hub request path never waits on a receiver. A single background dispatcher fans each queued
occurrence out to every enabled webhook subscribed to that event.

- **Request:** `POST` to the configured `url` with `Content-Type: application/json` and the
  body `{"eventId","event","createdAtMs","data"}`.
- **Headers:** `X-Myrlet-Event` (event name), `X-Myrlet-Event-Id` (the same value as
  `eventId`), and, when a `secret` is configured, `X-Myrlet-Signature-256: sha256=<lowercase
  hex>` computed as HMAC-SHA256 over the exact request body bytes. A webhook without a
  `secret` receives no signature header.
- **`eventId`:** `evt_` plus 32 lowercase hex characters. One occurrence has one `eventId`
  shared by every subscribed webhook, and retries of that occurrence reuse it, so a receiver
  can deduplicate on it.
- **Success:** any 2xx response. Anything else — a non-2xx status, a transport failure, or a
  10 s per-attempt timeout — is retried after the fixed delays 1 s, 5 s, and 15 s (three
  retries; four attempts in total).
- **Transport policy:** delivery uses the shared verified-TLS HTTP transport policy:
  certificates are verified, environment proxy variables are ignored, and redirects are
  never followed. A 3xx answer fails the attempt and is retried against the same configured
  URL; its `Location` target is never contacted, so a receiver cannot bounce a signed POST
  to a scheme or host the `hub.yaml` URL rule rejects.
- **Failure:** after the last attempt the delivery is dropped and one structured warning logs
  the webhook `id`, event name, `eventId`, attempt count, and a coarse reason. Neither the
  secret nor the URL is logged.
- **Bounds:** the queue holds 256 occurrences and at most 8 deliveries are in flight. A full
  queue or delivery budget logs a warning and drops the event instead of growing memory.

Delivery is best-effort and unordered: nothing is persisted across a Hub restart, a stopped
dispatcher does not drain the queue, and a webhook is never retried after the final attempt.
There is no durable outbox, no dead-letter store, no persistent delivery history, and no
replay API; recent delivery receipts stay in memory only (see
[Delivery receipts](#delivery-receipts)). Receivers that need stronger guarantees read
current state from the Hub API.

## Connectivity test

`myrlet webhook test <id>` (`POST /v1/webhooks/{id}/test`, Admin only) sends one
`webhook.test` event synchronously to the named configured webhook. It uses the same JSON
body shape and headers as an ordinary delivery, with `event` set to `webhook.test`, a fresh
`evt_…` `eventId`, and `data: {}`. When the webhook configures a `secret`, the body is signed
with the same `X-Myrlet-Signature-256` header; a webhook without a `secret` receives no
signature header. The test uses the same 10 s timeout, verified-TLS HTTP transport policy
(environment proxies ignored, redirects never followed), and URL safety as automatic
delivery. It is allowed for a disabled entry, makes exactly one attempt with no retries, and
is neither queued nor gated by the background delivery queue or in-flight budget.

The response is `200` with `{ webhookId, eventId, statusCode, latencyMs, error }`:

| Field | Meaning |
| --- | --- |
| `webhookId` | Configured webhook id named by the test. |
| `eventId` | Fresh `evt_…` identifier for this test occurrence. |
| `statusCode` | Target HTTP status code, or `null` when no HTTP response was received. |
| `latencyMs` | Elapsed wall-clock milliseconds of the single attempt. |
| `error` | `null` on a 2xx target response; otherwise one of the coarse reasons `non-2xx response`, `redirect refused`, `timed out`, or `request failed`. |

A target failure is reported in this `200` body, never as a Hub error. A malformed webhook
id is `400 InvalidInput`, an id not configured in `hub.yaml` is `404 NotFound`, and
authentication or tier failures use the standard `401` / `403` errors. Each explicit test
also records one receipt under [Delivery receipts](#delivery-receipts).

## Delivery receipts

The Hub keeps the most recent 50 completed outbound webhook deliveries in a bounded
in-memory ring shared across all webhooks, in completion order. The ring is cleared on Hub
restart and has no durable storage. Every automatic delivery that finishes its attempt budget
records one receipt, whether it succeeded (including after retries) or failed on its final
attempt; every explicit connectivity test records one receipt too. An occurrence dropped
before any attempt (full queue or full delivery budget) records no receipt.

Each `WebhookDeliveryReceipt` carries only metadata and a coarse failure reason:

| Field | Meaning |
| --- | --- |
| `eventId` | Occurrence `evt_…` id shared by subscribed webhooks and reused across retries. |
| `webhookId` | Configured webhook id. |
| `eventType` | Event name (`task.failed`, …, or `webhook.test` for an explicit test). |
| `statusCode` | Final attempt's HTTP status code, or `null` when no response was received. |
| `attempts` | Attempts made: 1–4 for automatic delivery, 1 for an explicit test. |
| `latencyMs` | Wall-clock milliseconds from the first attempt start through the recorded outcome, including retry delays. |
| `timestampMs` | Completion time when the outcome was recorded, in Unix milliseconds. |
| `error` | `null` on a 2xx outcome; otherwise the coarse reason from the final attempt. |

A receipt never contains the webhook `secret`, the request body, the target URL, or any
response body. Admin reads `GET /v1/webhook-deliveries` (CLI: `myrlet list webhook-deliveries`)
to get `{ deliveries: [...] }` ordered newest first. There is no pagination, filtering,
clearing operation, or replay API.

Out of scope: a Web UI for managing webhooks, CLI CRUD for webhook entries, filtering on
message content or severity, and inbound webhook triggers.
