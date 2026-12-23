# MCP Events and Shared Attention

> **Accepted `0.1.0` contract.** Issue #494 established this MCP Events shape. The first
> implementation is shipped for five event names. `worker.offline` remains a recognized,
> explicitly deferred event until the Hub has a lossless durable connection-end source.

Myrlet has one Owner-attention semantic surface. CLI `watch --until attention` and the Remote
MCP `myrlet_watch_attention` tool already share the DTOs and signal rules in
`crates/protocol/src/attention.rs`. MCP Events must consume the same attention substrate. It
must not create a second definition of unread Inbox messages, pending decisions, Owner mentions,
failed Tasks, or Worker attention.

## Boundary and goals

MCP Events adds durable, authenticated webhook subscriptions to the existing Remote MCP
endpoint. It does not add a generic event bus, a new Task lifecycle, a scheduler, or an event
driven Myrlet mutation path. The shipped first release supports
`inbox.attention_required`, `chat.owner_mentioned`, `task.failed`, `task.finished`, and
`worker.pending_approval`. `worker.offline` is catalogued for the shared contract but is not
advertised or subscribable yet.

The boundary has three layers:

```text
authoritative Store/Hub transition
        -> shared AttentionOccurrence or lifecycle occurrence
        -> Watch adapter                 -> WatchDecision
        -> MCP Events adapter            -> subscription match and webhook delivery
```

`WatchDecision` remains the output of a blocking or resumable Watch. MCP Events uses stable
event names and payload schemas. It never sends `WatchDecision` as a webhook body because
timeouts, remaining targets, and Watch cursors are Watch-specific concepts.

The first release supports Remote MCP over Streamable HTTP only. The local stdio MCP server
does not advertise or implement Events because it has no authenticated callback lifecycle.

## Shared attention substrate

The shared substrate owns signal classification and occurrence identity. Transport adapters own
waiting, subscription matching, serialization, and delivery.

### Existing Watch rules

The following rules are authoritative for both Watch and MCP Events:

- `is_inbox_attention` matches a new unread Inbox message or a pending decision request.
- `mentions_owner_or_admin` matches a Space Chat message that explicitly mentions `@owner` or
  `@admin`.
- Failed Tasks match the first observed transition into terminal `failed`.
- Worker attention includes a transition to `offline` and a transition into
  `pending_approval`.

The Watch adapter may use its existing baseline and resume machinery to wait for these signals.
The MCP Events adapter must receive durable occurrences from the Hub-owned source boundaries
listed below. It must not instantiate a second semantic classifier.

### Occurrence sources

| Signal | Authoritative source | First-release rule |
| --- | --- | --- |
| `inbox.attention_required` | Inbox message creation in the same Store transaction | Emit when `is_inbox_attention` is true. A message creates at most one occurrence of this event, even when it also carries a decision. |
| `chat.owner_mentioned` | Space Chat message creation in the same Store transaction | Emit when `mentions_owner_or_admin` is true. A Task-sender mention that also enters the Inbox may create one Chat occurrence and one Inbox occurrence because Watch exposes those as two distinct attention views. Each event name remains individually deduplicated. |
| `task.failed` | Task lifecycle transaction | Emit only when the Task changes from a non-failed status to terminal `failed`. Duplicate lifecycle reports emit nothing. |
| `worker.pending_approval` | Worker pairing transaction | Emit when pairing commits a non-revoked Worker with `pending` approval. Replays emit nothing. |
| `worker.offline` | Hub current-connection transition after replacement checking | **Deferred in the first release.** The WSS close path still needs one Store-backed occurrence writer after it proves that no replacement connection owns the Worker. Graceful Hub shutdown is suppressed. |
| `task.finished` | Task lifecycle transaction | Optional non-attention event. Emit only for the one unambiguous transition into terminal `finished`. |

`worker.offline` cannot use the in-memory `WatchWorkerTracker` as its durable source. The
tracker remains a Watch baseline helper. The Hub connection close path must provide the
authoritative transition and write the occurrence through the single Store writer so a
subscription delivery cannot depend on a process-local baseline.

The first release leaves `worker.offline` Watch-only because the Hub cannot yet provide that
Store-backed presence transition without a loss window. It must not be approximated by scanning
snapshots from the MCP Events dispatcher.

### Occurrence shape

The internal occurrence is a typed domain value and is separate from the OpenAI webhook JSON.
It contains:

- `event_name`
- stable `event_id`
- Hub commit time
- `space_id` when the signal is Space-scoped
- `task_id` when the signal is Task-scoped
- `message_id` for Inbox and Chat signals
- `worker_id` for Worker signals
- a small typed reason or subtype

An occurrence is created once per event name at the authoritative boundary. One committed
message may produce two different event names when it appears in both the Inbox and Chat
attention views. A retry never creates another occurrence of either event name.

## Event catalog

The MCP catalog uses component events instead of one overloaded `task.attention_required`
event. Attention is a Watch aggregate, and a webhook event must have one clear scope and
payload schema.

| Event | Filters | Minimal `data` |
| --- | --- | --- |
| `inbox.attention_required` | `space_id` and/or `task_id`, with at least one required | `message_id`, `space_id`, `task_id`, `attention_kind` |
| `chat.owner_mentioned` | `space_id` and optional `task_id` | `message_id`, `space_id`, nullable `task_id`, `mentions` |
| `task.failed` | `space_id` and/or `task_id`, with at least one required | `space_id`, `task_id`, `failed_at`, `failure_category` |
| `worker.pending_approval` | optional `worker_id` | `worker_id` |
| `worker.offline` | optional `worker_id` | `worker_id`, `offline_at` |
| `task.finished` | `space_id` and/or `task_id`, with at least one required | `space_id`, `task_id`, `finished_at` |

`task.*` events always carry a non-null `task_id`. A Space Chat mention without a Task is
represented by `chat.owner_mentioned`, never by a `task.*` event with a nullable Task ID.

Payloads do not contain Markdown, prompts, logs, failure diagnostics, credentials, or synthetic
URLs. ChatGPT can use existing read-only tools with the safe message or Task ID after receiving
an event. The acceptance suite must prove that this read-back path works for each message event.

## Remote MCP protocol

When Remote MCP is enabled, `initialize` advertises the `events` capability. The same
authenticated `POST /mcp` endpoint implements:

- `events/list`
- `events/subscribe`
- `events/unsubscribe`

These are MCP methods, not entries in `tools/list`. They obey the existing `mcp.enabled` and
authentication boundaries. The first release exposes Events only to OAuth subjects and the
opted-in Admin bearer. Worker bearer callers continue to receive only the Worker-execution
catalog. Worker-scoped subscriptions require a separate approved authorization design.

`events/list` returns only event definitions that the authenticated principal may discover.
Definitions use stable names, specific descriptions, `delivery: ["webhook"]`, an
`inputSchema`, and a `payloadSchema`. The small first catalog does not need pagination.

`events/subscribe` validates the event name, canonicalizes filter arguments, checks current
authorization, validates the callback and signing secret, verifies the callback challenge, and
creates or refreshes an idempotent subscription. The deterministic subscription identity is
derived from principal, callback URL, event name, and canonical arguments. Secret and expiry
are excluded from identity.

`events/unsubscribe` uses the original event name, arguments, and callback URL, authorizes
against the owning principal, and is idempotent. It does not reveal whether an inaccessible
Space or Task exists.

All non-replayable events return `cursor: null` and `truncated: false`. The server does not
claim to recover events missed while a subscription was inactive.

## Durable state and transaction boundaries

The first release uses two focused SQLite tables:

- `mcp_event_subscriptions` stores the principal identity, event name, canonical filters,
  callback URL, encrypted signing-secret reference, creation/update times, expiry, and
  revocation state.
- `mcp_event_deliveries` stores one immutable delivery body per `(subscription_id, event_id)`,
  delivery status, attempt count, lease, next-attempt time, and terminal reason.

No generic event bus, three-table polling outbox, or replay occurrence table is introduced.
Because the first release has no replay, an event with no matching active subscription does not
need a historical occurrence row. Delivery rows retain the exact body bytes used for retries.

For Inbox, Chat, and Task lifecycle signals, the owning Store transaction performs these steps:

1. commit the authoritative state change,
2. construct the one typed occurrence,
3. match active subscriptions under current authorization,
4. insert one pending delivery per matching subscription using
   `(subscription_id, event_id)` idempotency,
5. commit the state change and pending deliveries together.

The Hub may wake a dispatcher after commit, but the wakeup is only an optimization. Startup and
periodic scans of pending delivery rows are the recovery source.

Callback network requests never run while a SQLite write transaction is held. Callback
verification happens before activation, outside the Store transaction. A successful
verification cache is bounded and includes the principal, callback URL, and secret version.

## Callback security and delivery

The callback contract follows the OpenAI MCP Events guide:

- absolute HTTPS URL
- no embedded credentials or fragment
- resolve and validate public destination addresses at connection time
- preserve the original hostname for TLS verification
- refuse redirects and environment proxies
- require a single-use signed challenge before activation
- require `whsec_` followed by Base64 that decodes to 24–64 bytes
- send one event object per request
- cap the encoded body at 256 KiB
- preserve `eventId` and body bytes across retries
- refresh the signing timestamp and signature on every attempt
- do not retry `410` or `413`

The webhook body is:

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
  "cursor": null
}
```

The signature uses the exact body bytes and the standard
`<eventId>.<timestamp>.<body>` input. Required headers are `webhook-id`,
`webhook-timestamp`, `webhook-signature`, and `X-MCP-Subscription-Id`.

The proposed first-release delivery defaults reuse the existing bounded webhook schedule:
four total attempts with delays of 1 second, 5 seconds, and 15 seconds after the first
attempt. `2xx` is accepted. Timeouts, transport errors, `408`, `425`, `429`, and `5xx` are
transient. `3xx`, other `4xx`, `410`, and `413` are terminal. These values remain subject to
Maintainer approval in Issue #494.

Signing keys are usable secrets and cannot be stored as hashes. The Hub must encrypt them at
rest with a Hub-local master key, exclude them from CLI output, exports, and unencrypted
backups, and redact them from diagnostics. A plain `0600` SQLite file is not sufficient by
itself. Secret rotation is deferred until this storage policy is approved.

Before every delivery attempt, the dispatcher rechecks subscription status, expiry, principal
authorization, resource visibility, and filter match. A revoked or no-longer-readable
subscription is marked suppressed without calling the callback.

## Watch parity and verification

The implementation verification covers these parity requirements:

1. A new unread Inbox message or pending decision produces the same semantic match for Watch
   and `inbox.attention_required`.
2. A Space Chat `@owner` or `@admin` mention produces the same semantic match for Watch and
   `chat.owner_mentioned`.
3. A first transition into Task `failed` produces the same semantic match for Watch and
   `task.failed`.
4. Pending-approval uses the same meaning in Watch and MCP Events. Worker offline remains
   Watch-only until its durable Hub connection transition is implemented.
5. Watch output remains `WatchDecision`; MCP Events output remains the OpenAI webhook schema.
6. Replays, duplicate lifecycle reports, duplicate subscription requests, duplicate deliveries,
   authorization revocation, expiry, unsubscribe, restart recovery, callback verification,
   payload bounds, and retry classification all have deterministic tests.
7. The first end-to-end test proves one supported attention occurrence travels from the authoritative
   Store/Hub transition to a local mock receiver without a duplicate occurrence.

The implementation, schema migration, callback transport, delivery worker, and focused
end-to-end tests are present in `main`. Any future change to the supported event set or
callback contract requires a new Architecture Change decision.
