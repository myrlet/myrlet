# Hub API

Hub exposes authenticated HTTP commands/queries and an SSE event stream over HTTPS (or loopback HTTP for local development). Workers connect over WSS for wakeup hints, control frames and heartbeats, and call dedicated Hub HTTP endpoints for claims, Progress, Round Result/Usage, the Task-wide Result, ordered lifecycle reports, Activity, and Deliverable reporting. A Task's Rounds are read through dedicated bounded routes.

This document is the wire-contract reference: route tables, request/response DTO shapes, error codes, SSE mechanics, and Snapshot shape. The **semantic rules** behind these routes are owned elsewhere and linked from each section; this file keeps only the precise wire facts.

**Wire convention:** All HTTP request and response JSON bodies use **`camelCase`** consistently (no mixed `snake_case`/`camelCase` aliases).

### Error body

Every failure returns `{ "error": "<StableCode>", "message": "<fixed safe message>" }` without leaking internal SQLite, I/O, or filesystem causes. A permission-tier denial adds two optional fields so a client can explain the refusal without inventing policy:

```json
{
  "error": "Forbidden",
  "message": "the owner or admin tier is required for global reads",
  "requiredTier": "owner",
  "currentTier": "worker"
}
```

Every error body may also carry these optional, omitted-when-absent fields:

- `hint` — the next action that corrects the request, for a caller that never read this document.
- `field` — the request-body field that was rejected (for example a serde `unknown field` or `missing field` name).
- `param` — the query, path, or header parameter that was rejected.
- `requestId` — present **only** on a `5xx`, where it correlates the response with the Hub log. It is never an authorization, idempotency, or lookup capability, and `4xx` responses never include it.

A `400 InvalidInput` names the offending `param` or `field` where the Hub can identify it (malformed path identifiers, field-format validation, out-of-range query bounds, duplicate or unknown query parameters); a `400 BadRequest` covers a structurally invalid JSON body and reports the bounded serde message, with `field` set when the error names an unknown or missing field. A malformed identifier in the path is `400 InvalidInput`; a syntactically valid identifier that is simply outside the caller's visibility boundary still follows its route's concealment rule (`404 NotFound`). Query bounds such as `limit` and `maxDepth` are rejected when out of range and never silently clamped.

`401 Unauthorized` means the credential is missing, unknown, revoked, or otherwise invalid; it never names a tier. For bearer-authenticated CLI and Worker requests, it distinguishes a missing `Authorization` header, a header that is not `Bearer <token>`, and an unknown token in its `message`. Browser requests authenticate with the Web Admin cookie and receive `401` when that cookie is missing, invalid, or revoked. `403 Forbidden` means the credential authenticated but its authority is insufficient. A tier denial carries `requiredTier` / `currentTier`; a Worker-tier credential without `collaborate` on the Task's Space receives `403 NotTaskOwner` for live control with no tier fields. Claim admission requires the Task Space's `collaborate` grant (a denial is `403 Forbidden`); a Worker-tier credential on a Task management write receives a tier denial. `404 NotFound` may conceal a Task or Space outside a Worker's visibility boundary. A `405 MethodNotAllowed` carries an `Allow` header listing the methods the matched route accepts.

Space catalog failures use `409 SpaceExists`, `409 SpaceProtected`, and `409 SpaceInUse`, or `400 InvalidInput` for invalid fields. A Document write whose `expectedRevision` does not match the current revision returns `409 Conflict` with the current `revision` field. A Task referencing an unknown `spaceId` is `400 InvalidInput`. A first claim whose Context snapshot exceeds the fixed budget leaves the Task `queued` and returns `409 ContextSnapshotTooLarge`, naming the measured size and limit in its message. Deliverable and Artifact validation, size, and integrity errors are defined in [Deliverable Artifact and Link reporting](#deliverable-artifact-and-link-reporting).

Capability management returns `409 CapabilityExists` when the name is already listed and `409 CapabilityInUse` when a non-terminal Task still requires it. An `Idempotency-Key` is scoped to the effective caller and the operation. The caller is one CLI/API `credential_id`, one shared Web-login scope, one OAuth subject, or one Worker id — not one namespace shared by every API and Web writer. Repeating the same key with the same request body returns the original outcome, even after later state changes, while reusing it with a different body returns `409 IdempotencyConflict`. A miss under one caller is not filled from another caller's row. Transport and server failures use `413 PayloadTooLarge` for a body above the configured ingress bound, `408 RequestTimeout` when a request exceeds the configured timeout, `503 ServiceUnavailable` while the Hub is not accepting new commands, and `500 InternalError` with a `requestId` correlating the Hub log; no internal SQLite, I/O, or filesystem cause is echoed.

## Authorization on the Wire

The Hub distinguishes API callers from Worker principals. Use the [permission tiers](authorization.md#principals-and-permission-tiers) throughout this reference:

- **Global readers**: `readonly`, `owner` and `admin`. Read access is not limited to a Space.
- **Global writers**: `owner` (per-device API credential or promoted Worker) and `admin` (API credential or Web session). Only Admin may administer the Hub and Workers.
- **Worker operations**: a Worker credential at either Worker tier is required for WSS, claims, execution reports and originating Inbox messages. An API `owner` has no Worker identity.

For the `worker` tier, read authorization is established by the Task's claim (`claimedWorkerId`) or by the Worker's current grant on the Task's [Space](spaces.md#worker-space-grants), never by `preferredWorkerId` or by a parent, child, related-Task, dependency, or Task-ID relation. A claim keeps its own Task readable and reportable even after a Space grant is revoked. Related entries attached to a full read are limited to the direct parent, children, dependencies, and dependents whose own Space the Worker may read; edges never widen the Space boundary, and visibility does not expand recursively.

Global writers may edit, cancel, take ownership of, and manually trigger any Task regardless of `ownerWorkerId`. Task owner assignment is ownership metadata, not an authorization boundary, and creator provenance (`createdByWorkerId`) is immutable. Live Task control additionally accepts a Worker with `collaborate` on the Task's Space; `read` alone cannot claim or control. A Worker-tier credential is refused Task management writes with a tier denial.

For a `worker`-tier caller, lists are Space-scoped. Live control of a visible Task without `collaborate` returns `403 NotTaskOwner`; an invisible Task is concealed as `404 NotFound`. Ordinary Task management instead requires a global writer. The tier error shown above is an example, not an exhaustive list of readers.

An `admin` API bearer and a Web session both have Admin authority. The Admin CLI verifier is checked before the Worker verifier, so an Admin token collision can never authenticate as a Worker. Admin CLI bearers are never accepted on Worker-only paths (WSS, claims, Lifecycle, Progress, Result, Activity, Deliverable writes). The Web Admin cookie is accepted only for same-origin browser requests. Hub Local Root is available only through the local operating-system control path and is never accepted over HTTP. The full tier and credential lifecycle rules live in [Authorization — Principals and permission tiers](authorization.md#principals-and-permission-tiers) and [Authorization — Admin credential lifecycle](authorization.md#admin-credential-lifecycle).

### Task read responses

`GET /v1/tasks/{id}` returns `TaskReadResponse`, carrying the complete `task` record and the bounded `related` one-hop summaries:

```json
// A global reader, the claiming Worker, or a Worker with read access to the Task's Space
{ "task": { ... }, "related": [ ... ], "relatedTruncated": false }
```

- The response carries the complete `task` record and the bounded `related` list; it has **no** `summary` key.
- The current Task read routes return `TaskReadResponse` for a claimed Task or a Task in a Space the Worker may read, and `404 NotFound` otherwise. Edges never bypass the Space grant and a directly related Task is not returned when it is concealed.
- `related` carries one-hop relatives in readable Spaces as limited summaries (identifiers, `parentTaskId`, `depth`, `title`, `status`, `dependencies`, `blockedBy`) — never the prompt, input, expected output, external references, metadata, claim, Round data or outputs, Deliverable, run record, or Activity.
- `related` is bounded to `200` entries ordered by `(createdAtMs, id)`, read through the parent and reverse-dependency indexes. When a Task has more direct relatives than that page, `relatedTruncated` is `true`; the response is never silently short.
- Global Task reads return `related: []` and `relatedTruncated: false`; global readers already enumerate every Task, so the Hub does not run a second relation query. The bounded relation page is populated only for a Worker-scoped read and is filtered to Spaces the Worker may read.
- Visibility anchors on the claimed Task or readable Space and never expands recursively from a related Task.

Full Task records and Snapshot Task summaries carry one `rounds` projection, `RoundStats`. Related summaries omit it. It holds only derived aggregate facts and is never an independent source of truth:

```json
{
  "rounds": {
    "current": 2,
    "observed": 2,
    "settled": 1,
    "settledReceivedAtMs": 1764070042000,
    "completedSteps": 4,
    "knownSteps": 6,
    "activeMs": 420000,
    "usage": { "inputTokens": 1200, "outputTokens": 340, "cacheReadTokens": 0, "cacheWriteTokens": 0, "reasoningTokens": null }
  }
}
```

- `current` is the number of the one open Round, or `null` when no Round is open. `observed` counts every Round ever opened; `settled` counts Rounds with a recorded end. `settledReceivedAtMs` is the latest Hub-clock receipt time among settled Rounds and is absent when none is settled; it is the Hub-owned ordering marker for fleet settlement waits, never `Task.updatedAtMs` or a Worker-clock `endedAtMs`. `completedSteps`/`knownSteps` aggregate the known Round-local Progress snapshots; unknown future work is never implied. `activeMs` is accumulated actual work time across Rounds, never elapsed or idle time. `usage` is derived per Round and retained independently of Task usage; a missing or unattributable value is `null`, never zero.
- There is no stored whole-Task Progress document, Progress percentage, or Task-level usage counter. Per-Round Progress and Usage are read through the Round routes; `RoundStats` only aggregates them.
- The full record additionally carries `claimReleasedAtMs` (`null` until the claim terminal is proven and the claim is safely released), `workerOnline` (current connectivity), `controlAvailable` (whether a usable same-connection native control channel is currently proven), the durable `lastRejectedRequestId`, and the optional `failureDiagnostic` retained from a zero-round `terminated` report (bounded to 2 KiB; absent otherwise). Freshness fields describe live reachability only; the persisted status is never rewritten from heartbeat observation.
- The run facts (`executorKind`, `model`, `sessionId`, `startedAtMs`, `endedAtMs`, `endOutcome`) are task-wide observations and carry no `usage`. `endOutcome` is `completed`, `failed`, or `interrupted` when the Worker observed a conclusive final native turn ending, and absent otherwise (unknown); it is not a Task success verdict. It never carries Activity item bodies; read those through `GET /v1/tasks/{id}/activity`. The Deliverable shape is owned by [Deliverables](deliverables.md); Round, Activity, and run-record semantics are owned by [Harness integration](harness-integration.md#rounds).

`GET /v1/tasks/{id}/tree` uses the same `related` / `relatedTruncated` page for a Worker anchor. Global reads leave `related` empty because their global reads already expose every Task.

Every HTTP, SSE, WSS, Snapshot, and resource path enforces authorization at the Hub. Client-side filtering is not an authorization boundary. Space grants are enforced on Task discovery, full Task and Round reads, Activity, Result, Deliverable and archive reads, claim admission, and live control.

### Round reads

Rounds are durable Task-local children read only through bounded routes; there is no general client Round mutation API. Round numbers are positive, Task-local, monotonic from 1.

```json
{
  "rounds": [
    {
      "taskId": "ABCDEFGHJKMNPQRS",
      "number": 2,
      "startedAtMs": 1764070000000,
      "endedAtMs": 1764070042000,
      "settledReceivedAtMs": 1764070042500,
      "reason": "idle",
      "requestId": "req_7f3c",
      "completedSteps": 3,
      "knownSteps": 3,
      "hasResult": true,
      "usage": { "inputTokens": 1200, "outputTokens": 340, "cacheReadTokens": 0, "cacheWriteTokens": 0, "reasoningTokens": null },
      "toolDurationMs": 42000,
      "toolCallCount": 8,
      "toolErrorCount": 1
    }
  ],
  "nextAfter": null
}
```

- `RoundSummary` carries `taskId`, `number`, `startedAtMs`, nullable `endedAtMs`, optional `settledReceivedAtMs`, nullable `reason`, nullable `requestId`, `completedSteps`, `knownSteps`, `hasResult`, nullable `usage`, and optional `toolDurationMs`/`toolCallCount`/`toolErrorCount`. The three tool metrics are absent when tool telemetry was not observed; when present, `toolDurationMs` is the summed duration of completed tool calls clamped to the Round duration, `toolCallCount` is the completed tool-call count, and `toolErrorCount` is the completed error count (never greater than the call count). `endedAtMs` is the Worker-clock execution boundary; `settledReceivedAtMs` is present once the Hub accepts the settlement and is the Hub-clock receipt time, never a replacement for `endedAtMs`. `reason` is one of `idle`, `interrupted`, `closed`, `terminated`, `cancelled`, `timeout`; `requestId` is the correlated append that opened the Round when one was recorded.
- `RoundDetail` flattens the same summary and adds `progress` (the ordered Round-local step array, `null` when unreported) and `result` (the Round Result text, `null` when no complete output exists). `RoundDetail` never carries the Task-wide Result.
- `RoundPage` returns `rounds` ascending and `nextAfter` (the last returned number, `null` on the last page). The page stops at the fixed [rounds page bound](storage.md#fixed-constants).
- A request for `rounds/{number}` for a Task outside the caller's visibility follows the Task read rule; a valid Task with a number that never existed is `404 NotFound`. The claiming Worker and any Worker with `read` on the Task's Space may read Rounds; related-Task edges never grant Round access.

### Task list filters and pagination

`GET /v1/tasks` accepts optional filters and keyset pagination and keeps its bounded newest-first default. Global readers see every Task; a `worker`-tier credential sees only Tasks in Spaces it may read, and its `totalTasks` and truncation reflect that boundary:

- Filters: `status` (one of the ten statuses `draft | held | queued | starting | running | idle | closing | finished | failed | cancelled`), `parentTaskId`, `spaceId`, `claimedWorkerId`, `ownerWorkerId`, and `archived`. Filters combine with `AND`; an absent filter is not applied. `spaceId` is an exact match against the Task's referenced [Space](spaces.md). `archived` is `include` (default; no archive predicate), `exclude` (`archived_at_ms IS NULL`), or `only` (`archived_at_ms IS NOT NULL`). A `status=draft` filter selects drafts explicitly; an unfiltered list and the Snapshot also include them. Only the Active/queued backlog, wakeup, and claim candidates exclude drafts, and no queued count includes them.
- Pagination: `limit` (`1..=2000`, default `500`) and `cursor`. A `limit` outside the range is `400 InvalidInput` naming `limit`; it is never clamped. The cursor is the opaque `nextCursor` a previous response returned. The page is ordered by `(createdAtMs DESC, id DESC)`; the cursor encodes the last returned `(createdAtMs, id)`, so a page continues strictly after it without offset drift as new Tasks arrive.
- Snapshot, list and tree reads stop at the [Task page byte bound](storage.md#fixed-constants) or the requested item limit, whichever comes first. The first item is always returned when available. For a clipped tree, page through direct children by `parentTaskId` and fetch individual details.
- Every page reports `totalTasks` (the total matching the filters within the caller's boundary, not the page), `truncated` (whether more matches remain), `nextCursor` (`null` on the last page). A Task summary shape is unchanged from the Snapshot summary and always carries `priority` (`high`, `normal`, or `low`); a full Task read carries `task.priority` in its `TaskDefinition`, where `normal` is omitted on the wire.
- An unknown or repeated Task list query parameter, unknown `status` or `archived` value, or malformed `cursor` is a `400`; filtering never bypasses the Space read boundary.

### Eligibility diagnostics

`GET /v1/tasks/{id}/eligibility` returns the base `TaskEligibility` (`taskId`, `claimable`, `blockedBy`) plus a `diagnostics` object with read-only hints that explain why a `queued` Task is not being claimed. These are advisory observations over the current Hub state, never a reservation or a scheduling decision:

- A `draft` is never claimable (`claimable: false`) regardless of Worker availability, dependencies, or elapsed time; its diagnostics describe capability fit but cannot release it.

- `onlineEligibleWorkerCount`: online, approved, unrevoked, non-draining Workers that satisfy the configured eligibility predicate — configured `slots > 0`, every `requiredCapabilities` entry reported, and at least one configured Executor kind compatible with the completion policy. This is configured Slot capacity, not live free capacity: which Slots are busy is Worker-local, and the Hub never reserves one. It means a single Worker that could run the Task when a Slot is available, not one with a currently idle Slot.
- `missingCapabilities`: `requiredCapabilities` names that no **online** non-draining Worker (approved, unrevoked — not only fully eligible ones) reports. Capability coverage is judged across all online non-draining Workers, so two Workers that each cover one required capability report no missing name even when no single Worker covers both.
- `workerWithPreferredExecutorKindOnline`: whether any online non-draining Worker matches the Task's soft `preferredExecutorKind` (`null` when the Task sets no such preference). Executor preference is evaluated only against that Worker's compatible configured kinds; an incompatible preferred kind never counts as a match.
- `queuedForMs`: elapsed time since the Task was created (`now - createdAtMs`); `null` unless it is `queued`. The Hub stores no separate queue-entry timestamp, so any time the Task spent `held` before it became `queued` is included.
- A pending approval gate can leave `onlineEligibleWorkerCount` at `0` while Workers are online; the field therefore reflects approval and capability fit, not raw connectivity.

## Endpoint Surface

### Public & Health

| Method & Path | Purpose |
| --- | --- |
| `GET /v1/health` | Unauthenticated liveness response `{ status, version?, revision? }`. `version` is the Hub package version; `revision` is the embedded Git revision when built from a checkout. |
| `POST /v1/worker/pair` | Redeem a one-time pairing code (`{ enrollmentCode, workerId? }`) for `{ workerId, credential }` in one step (omitted ID uses the suggested ID or a generated one) (body/timeout/concurrency bounded). |
| `GET /.well-known/oauth-protected-resource` | Opt-in RFC 9728 protected-resource metadata for Remote MCP; `404 NotFound` unless `mcp.enabled` and `mcp.oauth` are configured. |
| `POST /mcp` | Opt-in Remote MCP JSON-RPC 2.0 over Streamable HTTP (`tools/*`, `events/*`); `404 NotFound` unless `mcp.enabled` is true. |
| `GET /mcp` | Opt-in authenticated Streamable HTTP SSE stream pushing best-effort high-signal hints as standard MCP `notifications/message` frames (OAuth or opted-in API bearer); `404 NotFound` unless `mcp.enabled` is true. |

### Remote MCP

Hub-native Remote MCP is opt-in through `hub.yaml` (`mcp.enabled`, default `false`); while disabled `/mcp` and `/.well-known/oauth-protected-resource` have no route surface and return `404 NotFound`. When enabled, the Hub is a stateless Streamable HTTP endpoint on its own origin with no sidecar proxy, no separate OAuth authorization server, no OAuth Dynamic Client Registration, and no loopback HTTP hop: tools execute directly against Hub in-process state. `mcp.mode`, `mcp.allowAdminToken`, and `mcp.oauth.allowedSubjects`/`allowedEmails` are read from the effective runtime settings on every request, so Admin `PATCH /v1/settings/runtime` changes apply immediately without restarting; `mcp.enabled` and the OAuth `issuer`/`publicResourceUrl`/`jwksUrl` bootstrap fields remain `hub.yaml`-only.

- **`POST /mcp`** accepts JSON-RPC 2.0 requests, notifications, and batches (`initialize`, `notifications/initialized`, `ping`, `logging/setLevel` for non-Workers, `tools/list`, `tools/call`, `events/list`, `events/subscribe`, and `events/unsubscribe`) and responds with `application/json`. A body containing only notifications returns `202 Accepted` with no body. The optional `MCP-Protocol-Version` header accepts `2024-11-05`, `2025-03-26`, or `2025-06-18`; any other value returns `400 BadRequest`. `initialize` echoes a supported requested revision or `2025-06-18` and returns a 4-6 line `instructions` cold-start pointer to read `prompt:hub`, inspect Spaces and Roles (`list spaces` / `list roles`), read `prompt:space:<id>`, `doc:space:<id>:memory`, and `doc:space:<id>:board` before acting in a Space, and prefer native `parentTaskId` / `dependsOn` / `tags` orchestration; it also **explicitly discloses that all notifications, webhooks, and watch wakes are best-effort hints (not guaranteed delivery or current state) so callers must read authoritative state before acting**. Local `myrlet mcp` returns the same guidance. Remote MCP advertises the `logging` and `events` capabilities for non-Worker callers; Worker-only callers advertise neither. The local stdio server advertises `logging` for its `notifications/message` frames but does not advertise `events/*` webhook subscriptions.
- **`GET /mcp`** opens an authenticated Streamable HTTP SSE stream for OAuth and opted-in API callers, including `readonly`, delivering best-effort high-signal notifications from the shared `EventBroadcaster` as standard MCP `notifications/message` frames (`level: "info"`, `logger: "myrlet"`). It shares the fixed live-stream pool with `/v1/events`; a stream permit is acquired before subscription and held until the response body ends, and overflow returns `503`. Authorization is revalidated every 60 seconds and before authority-affecting signals, including `settings.security_trust` updates from `PATCH /v1/settings/runtime`; Worker bearers are rejected with `403`. **`DELETE /mcp`** returns `405 MethodNotAllowed` with `Allow: GET, POST` when enabled because Remote MCP holds no server session to delete.
- **Tool catalog and annotations:** Remote `tools/list` filters by mode and caller. The local stdio catalog is unfiltered, with authorization enforced on calls. Both use the same definitions and MCP annotations (`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint`) for shared tools. Both transports require an inline `progress` step array for `myrlet_report_progress`; syncing the local `rounds/<n>/progress.json` remains the execution-local `myrlet progress` command. Successful `tools/call` results carry compact JSON text; Hub or argument failures return `isError: true`; an unknown or mode-disallowed tool returns a JSON-RPC `-32602` error.
- **MCP Events:** `events/list`, `events/subscribe`, and `events/unsubscribe` are Remote protocol methods, not tools. See [subscription fields and permissions](mcp-events.md#remote-mcp-events-subscriptions-events). The tool mode does not govern them.
- **Safety modes (`mcp.mode`):**
  - `read_only` (default) exposes only `readOnlyHint: true` tools: `myrlet_list_tasks`, `myrlet_show_task`, `myrlet_chat_list`, `myrlet_list_messages`, `myrlet_show_doc`, `myrlet_watch_attention`, `myrlet_stats`, `myrlet_list_workers`, `myrlet_list_roles`, and `myrlet_owner_brief`.
  - `light_actions` adds `myrlet_answer_message`, `myrlet_append_task`, `myrlet_chat_post`, and `myrlet_update_doc`.
  - `full` adds `myrlet_submit_task`, `myrlet_close_task`, `myrlet_cancel_task`, and `myrlet_retry_task`.
  - The Hub enforces the mode on both `tools/list` (disallowed tools are omitted) and `tools/call` (disallowed tools are rejected with JSON-RPC `-32602`).
  - A Worker-credential bearer sees only Worker tools, none in `read_only`. Worker `light_actions` adds `myrlet_report_progress`, `myrlet_report_result`, `myrlet_register_link`; Worker `full` adds `myrlet_claim_task`, `myrlet_settle_task`. These direct operations require no live WSS connection (`409 StaleWrite` otherwise) and hold the per-Worker fence across the mutation. Even an owner-tier Worker bearer uses this catalog, not the coordination tools.
- **OAuth 2.1 Resource Server:** When `mcp.oauth` is configured, `GET /.well-known/oauth-protected-resource` returns RFC 9728 JSON `{ resource, authorization_servers: [issuer], bearer_methods_supported: ["header"] }`. A missing or invalid Bearer token on `POST /mcp` returns `401 Unauthorized` with `WWW-Authenticate: Bearer resource_metadata="<publicResourceUrl>/.well-known/oauth-protected-resource"` so OAuth-capable clients can start authorization. Incoming JWT Bearer tokens are verified (`RS256` or `ES256`) against a cached OIDC discovery/JWKS key set (or the configured `jwksUrl`), checking signature, `iss`, `exp`, optional `nbf`, `aud` when configured, and the effective strict `mcpOAuthAllowedSubjects`/`mcpOAuthAllowedEmails` runtime allowlists; an empty allowlist fails closed. OIDC discovery and JWKS fetches refuse redirects and environment proxies, resolve only to public addresses (plain HTTP loopback is allowed only for an explicit loopback literal or `localhost`), and a discovered `jwks_uri` must share the issuer's scheme, host, and port. Concurrent cache refreshes share one in-flight fetch; waiting for that fetch is bounded, with overflow returning `503 ServiceUnavailable`, and invalid-signature refresh attempts claim their cooldown before waiting. While OAuth is configured, `PATCH /v1/settings/runtime` rejects a resulting pair of empty allowlists. No token, key, or discovery document is persisted or logged.
- **Optional API bearer:** `mcp.allowAdminToken` (default `false`) admits API bearers on GET and POST, not Web cookies. `readonly` is capped at read-only tools in all modes. See [Remote MCP authority](authorization.md#remote-mcp-resource-server).

#### MCP limits and write recovery

Both transports accept up to 32 batch entries and budget 8 MiB per response. An oversized batch is rejected before execution (`-32600` for requests). A batch is not atomic. Keep earlier receipts and inspect each ID: `-32000` can mean the request **ran** but its response did not fit, or a later request was **not executed** because the budget ran out. Read authoritative state before retrying. The stdio server also limits input to 2 MiB per line and rejects duplicate pending IDs or calls beyond 32 pending tool calls without executing them. Remote `myrlet_watch_attention` calls share the stream pool with SSE and Worker WSS; an over-limit call fails immediately before baseline reads or broadcaster subscription, while each Store poll still borrows a command permit.

For `myrlet_report_result`, omitting `round_number` targets the Task: Remote requires `text` or `clear: true`, while stdio can read local `result.md` if text is omitted. With `round_number`, send explicit text for that Round. On Remote, `clear: true` omits the text field (no text update); stdio's Round branch ignores `clear` and may use the local file for omitted text. Do not use `clear` as a portable Round deletion. Both MCP transports return `myrlet_settle_task` results as JSON text containing `{ taskId, outcome, receipts }`.

### Embedded Web UI (Admin-only)

`hub` embeds the built React/TypeScript/Vite Client (`apps/web`) in its binary and serves it from the Hub origin, so the browser talks to the same origin as the API (zero CORS).

- The embedded Web UI requires the Hub's shared Web login credential at a native login form and then uses the separate opaque browser session carried in a same-origin HttpOnly cookie; it does not expose Worker-tier or Owner-tier access. A future Desktop shell must use an explicitly defined secure authentication transport; it does not inherit the browser-cookie contract by assumption. Programmatic HTTP clients use an API or Worker bearer credential; the Hub enforces authorization per route.
- The Web **Remote MCP** indicator can show `Unknown` even when enabled: the authenticated SSE route is not a public health probe.
- `GET`/`HEAD` on UI paths not claimed by explicit routes serves a static asset; unknown non-asset paths fall back to `index.html` for client-side (SPA) routing.
- Enabled by default (`uiEnabled: true`); set `uiEnabled: false` in `hub/hub.yaml` to disable it, after which UI paths return the JSON `404 NotFound` error body.
- `/v1/*` NEVER falls back to HTML: an unknown `/v1/*` path always returns the JSON `404 NotFound` error body, whether or not the UI is enabled.
- Every UI response carries strict security headers: `Content-Security-Policy` (self-only scripts and connections, `frame-ancestors 'none'`), `X-Content-Type-Options: nosniff`, `Referrer-Policy: same-origin`, and `X-Frame-Options: DENY`. `same-origin` withholds the referrer from every cross-origin request; `no-referrer` cannot be used because Chromium sends `Origin: null` on the native login form POST, which the Hub's same-origin check rejects.
- The shared Web login credential (a random Web Admin Token or an operator-chosen passphrase) is submitted only through the native same-origin login form. A successful login issues a separate opaque random browser session, carried in a persistent HttpOnly cookie; the credential itself is never in the cookie. The form is not intercepted by application JavaScript; no credential or session is copied into JS state, `localStorage`, `sessionStorage`, URLs, or packaged Web assets. The cookie and CSRF rules are owned by [Authorization — Principal and permission tiers](authorization.md#principals-and-permission-tiers); rotating the shared credential deletes every browser session.

### Authentication and Admin Credential Lifecycle

| Method & Path | Authorization and contract |
| --- | --- |
| `POST /v1/auth/web/login` | Public same-origin login using `Content-Type: application/x-www-form-urlencoded` with one `password` field carrying the shared Web login credential (random Web Admin Token or chosen passphrase). This native-form endpoint is the sole exception to authentication-before-body-parsing: it enforces the global request-body bound (8 KiB for the form) and same-origin `Origin` check, reads and verifies the credential, then returns `303 See Other` to `/` with the `myrlet_admin` cookie set to a **new opaque browser session**, never to the submitted credential. Passphrase verification is salted, costed, and bounded to four concurrent derivations; the bounded form is read before a derivation slot is taken. The request body is never logged. An invalid or absent credential returns `303 See Other` to the fixed `/?sign-in=failed` marker with no cookie, so the browser stays on the login form and the generic message never includes the submitted credential. |
| `POST /v1/auth/web/logout` | Public same-origin logout; no body required. Enforces the same same-origin `Origin` check as login (a missing or mismatched `Origin` is refused). Ends the presented browser session server-side and clears this browser's `myrlet_admin` cookie with an expired value, returning `204`; it does not rotate or revoke the shared Web login credential. |
| `GET /v1/admin/credentials` | Admin CLI bearer or Web Admin cookie. Lists issued per-device CLI/API credentials as `{ credentials: [{ credentialId, tier, label?, createdAtMs }], currentCredentialId? }`; `tier` is `"admin" \| "owner" \| "readonly"`, `currentCredentialId` names the authenticating CLI bearer when applicable and is omitted for a Web session; never returns token material. |
| `POST /v1/admin/credentials` | Admin CLI bearer or Web Admin cookie. Issues one new per-device CLI/API credential from optional `{ tier?: "admin" \| "owner" \| "readonly", label?: string }` (default `tier: "admin"`, `label` up to 64 UTF-8 bytes), generates the secret once in `<credentialId>.<secret>` format, returns `201 { credentialId, credential, tier, label? }` once, and persists only its SHA-256 verifier, tier, and optional label. This authenticated Admin operation replaces Device Authorization; there is no unauthenticated request, polling, or approval endpoint. |
| `DELETE /v1/admin/credentials/{credentialId}` | Admin CLI bearer or Web Admin cookie. Revokes another CLI credential and returns `204`; attempting to revoke the credential authenticating the request returns `403 CannotRevokeOwnCredential`. |
| `POST /v1/admin/web-token/rotate` | Admin CLI bearer only; Web browser session is not accepted for this route so the shared credential is never returned to frontend JavaScript. Replaces the shared credential with a fresh random Web Admin Token, deletes every browser session, and returns `{ webAdminToken }` once; the CLI displays it once to the terminal and never persists or logs it. Returns `409 WebAdminTokenNotProvisioned` if no shared credential exists; Local Root creates the initial credential (token or passphrase) and may create or rotate either mode through the local socket. |

Local Root has no HTTP route. Except for offline `restore --local`, a Local Root command connects to `$MYRLET_HOME/hub/admin.sock`; it is never translated into a bearer request. The local-only command surface and peer-credential checks are defined in [Authorization — Hub Local Root](authorization.md#hub-local-root).

### Reads (global and Worker-scoped)

| Method & Path | Authorization and purpose |
| --- | --- |
| `GET /v1/snapshot` | Global readers. Primary global read view: cluster/Worker inventory, bounded Task summaries with derived Round statistics, and current claims. Not a Worker-scoped route. |
| `GET /v1/tasks` | Global readers for any Task; a Worker for Tasks in Spaces it may read. Bounded Task summaries; filters, ordering, and keyset pagination are owned by [Task list filters and pagination](#task-list-filters-and-pagination). |
| `GET /v1/tasks/{id}` | Global readers may read any Task in full. A Worker may read its claimed Task or any Task in a Space where it holds `read` in full; otherwise `404 NotFound`. |
| `GET /v1/tasks/{id}/tree` | Global readers may read the bounded tree. Worker access is anchored to its claimed Task or a readable Space Task and returns only the anchor Task plus the fixed one-hop related-Task page filtered to readable Spaces. Optional `?direction=ancestors\|descendants` (default `descendants`), `?maxDepth=<1..5>` (default `5`), and `?limit=<1..500>` (default `200`) bound the global walk; an unknown or repeated parameter, an unknown direction, or an out-of-range `maxDepth` / `limit` is `400 InvalidInput` (never clamped), and `truncated` reports whether the bound clipped the tree. A Worker-scoped read rejects `direction`, `maxDepth`, and `limit` with `400 InvalidInput` because its response is always the fixed anchor page. |
| `GET /v1/tasks/{id}/eligibility` | Global readers may inspect any Task. A Worker may inspect its claimed Task or a Task in a readable Space. Diagnostics are owned by [Eligibility diagnostics](#eligibility-diagnostics). |
| `GET /v1/tasks/{id}/rounds?after=<number>&limit=<n>&sinceMs=<ms>` | Global readers for any Task; the claiming Worker or a Worker with `read` on the Task's Space. Rounds ordered by ascending `number`, starting after `after`; optional `sinceMs` is an inclusive lower bound on `startedAtMs`. `limit` defaults to 20 and accepts `1..=100`; an unknown or repeated parameter, a negative or malformed `sinceMs`, or an out-of-range `limit` is `400 InvalidInput`. Returns `RoundPage { rounds: [RoundSummary], nextAfter: <number>\|null }`. |
| `GET /v1/tasks/{id}/rounds/{number}` | Global readers for any Task; the claiming Worker or a Worker with `read` on the Task's Space. Returns `RoundDetail`, the flattened `RoundSummary` plus `progress` and `result`. A number that never existed is `404 NotFound`. |
| `GET /v1/tasks/{id}/activity?after=<seq>&limit=<n>` | Global readers for any Task; the claiming Worker or a Worker with `read` on the Task's Space. Paginated Task-global Activity timeline ordered by `seq`. Pages stop at 2 MiB of items or the requested limit. Continue with `nextSeq`. `after` and `limit` are the only accepted query parameters; an unknown or repeated parameter, an out-of-range `limit` (`1..=1000`, default `200`), or `round` is `400 InvalidInput`. Activity is one ordered stream, not filtered by Round; callers filter client-side by each item's optional `roundNumber`. |
| `GET /v1/tasks/{id}/archive` | Global readers for any Task; the claiming Worker or a Worker with `read` on the Task's Space. The exact uncompressed Harness stdout bytes; `404` when absent or unconfirmed. Never included in summaries or related reads. |
| `GET /v1/tasks/{taskId}/deliverable/artifacts/{artifactId}` | Global readers for any Task; the claiming Worker or a Worker with `read` on the Task's Space. Downloads one confirmed Artifact as an attachment. |
| `GET /v1/events` | Global readers. [Live invalidation](#live-invalidation) only. |
| `GET /v1/workers` | Global readers. Returns `{ workers: [SnapshotWorker] }`, the shared operational list view. Each entry is `SnapshotWorker`: connectivity and approval status, inventory (`slots`, `capabilities`, ordered `executors` with their advisory `models`, and the optional display-only `osFamily` with `null` when missing or undetected), the derived `unknownCapabilities` list, the latest resource-metric sample with freshness, `permissionTier`, the Hub-stored `draining` switch, and the Worker `name`. The list omits the three detail-only fields — `claimableTaskIds`, `createdAtMs`, and `rotatedAtMs` — which appear only on `GET /v1/workers/{id}`. For non-Admin readers of the detail endpoint, `claimableTaskIds` is an empty list and both timestamps are absent; Admin additionally receives the credential lifecycle times. |
| `GET /v1/workers/{id}` | Global readers. Returns `WorkerDetailView`: `worker` is the same `SnapshotWorker` entry as the list, including the latest resource-metric sample and freshness, and `claimableTaskIds` is always present — an empty `[]` for non-Admin readers. Admin additionally receives the credential lifecycle times: `createdAtMs` is always present in the Admin view, while `rotatedAtMs` is omitted (not `null`) until a rotation timestamp exists, and `claimableTaskIds` carries the bounded list of that Worker's claimable Task IDs (empty when it may not claim, including while draining), in [claim order](task-model.md#task-priority), using the same configured eligibility predicate as wakeup, claim admission and `onlineEligibleWorkerCount` (plus queued/dependency readiness), including completion-policy Executor compatibility. See [Wakeup and claim](worker-protocol.md#wakeup-and-claim). |
| `GET /v1/settings/security-trust` | Admin only. Read the Hub-wide trust policy `requireWorkerApproval`. Its semantics are owned by [Authorization — Worker trust and approval](authorization.md#worker-trust-and-approval). |
| `GET /v1/settings/runtime` | Admin only. Read the effective runtime settings as `RuntimeSettings`: `archiveRetentionDays`, `mcpMode`, `mcpAllowAdminToken`, `mcpOAuthAllowedSubjects`, and `mcpOAuthAllowedEmails`, each `{ value, default, source }` where `source` is `override` (stored in `hub_settings`) or `default` (the `hub.yaml`/built-in startup default). `archiveRetentionDays.value` and `.default` are nullable; lists are always arrays. See [Storage — Overridable defaults](storage.md#overridable-defaults). |
| `GET /v1/capabilities` | Any authenticated tier. Returns `{ capabilities: [{ name, description, createdAtMs }] }`. See [Authorization — Capability list](authorization.md#capability-list). |
| `GET /v1/spaces` | Global readers receive the whole Space catalog, id-ordered, as `{ spaces: [Space] }`. A Worker receives only Spaces where it holds `read` or higher. See [Spaces](spaces.md). |
| `GET /v1/spaces/{id}` | Global readers read any Space; a Worker with `read` reads one Space, otherwise `404 NotFound`. |
| `GET /v1/spaces/{id}/grants` | Global readers. Explicit per-Worker grants for one Space, Worker-ID ordered. |
| `PUT /v1/spaces/{id}/grants/{workerId}` | Admin only. Create or change one explicit grant `{ level: "read" \| "collaborate" }`. `general` is immutable by default; same level is idempotent; emits `space.changed`. |
| `DELETE /v1/spaces/{id}/grants/{workerId}` | Admin only. Revoke one explicit grant; absent grant is `404`; emits `space.changed`. |
| `GET /v1/prompts` | Global readers. Returns `{ prompts: [{ id, name, byteLength, isDefault, createdAtMs, updatedAtMs }] }`, id-ordered. `isDefault` is derived from the shipped Hub template and the effective Hub text; a named Prompt is always false. See [Scoped Prompts and Context](context.md#management). |
| `GET /v1/prompts/{id}` | Global readers. One scoped or named Prompt including its `text` and derived `isDefault`; a `space:` or `worker:` scope whose Space or Worker does not exist, and an unconfigured Prompt or named key, are `404 NotFound`. |
| `GET /v1/roles` | Global readers. Returns `{ roles: [{ name, description, promptKey, spaceId, priority, tags, routing, execution, createdAtMs, updatedAtMs }] }`, name-ordered. See [Roles](#roles-and-readable-handles). |
| `GET /v1/roles/{name}` | Global readers. One Role record by canonical slug; malformed name is `400 InvalidInput`, missing is `404 NotFound`. |
| `GET /v1/stats` | Global readers. Lightweight read-only Hub operations overview: online/offline Worker counts, Task counts per status, and queued-wait counts. See [Hub operations statistics](#hub-operations-statistics). |
| `GET /v1/stats/usage` | Global readers. Read-only usage and latency aggregation over a Space and/or Task-creation-time cohort: Task terminal-state counts, total Rounds, token totals and cache hit rate, settled-Round duration percentiles, and a per-Worker breakdown. Optional `spaceId` and `since` (positive duration or RFC3339). See [Usage and latency statistics](#usage-and-latency-statistics). |
| `GET /metrics` | Global readers. Read-only Prometheus text exposition of bounded-label Hub gauges and counters. See [Prometheus metrics](#prometheus-metrics). |

### Coordinator Documents

Three fixed Markdown slots — `hub:memory`, `space:<id>:board`, and `space:<id>:memory` — hold coordinator-only state. Global readers can inspect current and prior revisions; only global writers can replace the document; authorization is established before any Document or Space lookup, so an ordinary Worker credential receives `403 Forbidden` with no existence oracle, and the documents never enter Task Context. A malformed Document ID is `400 InvalidInput`; a Space-scoped slot whose Space does not exist is `404 NotFound`. A `Document` carries `{ id, spaceId, markdown, revision, updatedBy, updatedAtMs }`, where `updatedBy` is `{ kind: "admin" }` or `{ kind: "worker", workerId }`. A `DocumentMetadata` carries the same fields except `markdown`. An existing Space's unwritten slot, and unwritten `hub:memory`, return `revision: 0` with empty `markdown` for a full read or null attribution/timestamp for either projection.

| Method & Path | Authorization and purpose |
| --- | --- |
| `GET /v1/documents/{id}[?metadataOnly=true\|false]` | Global readers. Read the current Document; `404 NotFound` when a referenced Space does not exist; `revision: 0` with empty `markdown` when the slot is uninitialized. `metadataOnly` defaults to `false`; `true` returns `DocumentMetadata` without reading or returning the Markdown body. An unknown or repeated parameter or a value other than `true`/`false` is `400 InvalidInput`. |
| `PUT /v1/documents/{id}` | Global writers. Replace the Document with `{ markdown, expectedRevision }`; Markdown is bounded to 64 KiB UTF-8. A mismatched `expectedRevision` returns `409 Conflict` carrying the current `revision` and changes nothing. One transaction archives the prior revision, prunes `document_revisions` to the five most recent prior revisions, and advances `revision` by one. Document writes never invalidate Worker claim refusals. |
| `GET /v1/documents/{id}/revisions[?revision=N]` | Global readers. Return `{ revisions: [{ revision, markdown, updatedBy, savedAtMs }] }`, newest first, limited to the retained prior revisions (at most five); `revision=N` selects one retained revision and returns `404 NotFound` when it is not retained. An unknown, repeated, or non-positive query parameter is `400 InvalidInput`. |

### Roles and Readable Handles

Role records are static Task blueprints (`{ name, description, promptKey, spaceId, priority, tags, routing, execution }`); the blueprint model is owned by [Collaboration — Roles and Readable Handles](collaboration.md#roles-and-readable-handles). Reads require a global reader; writes require Admin, and authorization runs before path validation or existence lookup. At submit time only, the Hub resolves `role` by loading the Role and its optional Named Prompt, filling omitted `spaceId`/`priority`/`routing`/`execution` fields, merging tags with the automatic `role:<name>` tag, and composing the referenced Named Prompt before the Task prompt. Once created, the Task is an ordinary immutable snapshot: editing or deleting the Role affects only future submissions and there is no background reconciler.

A Task `handle` is optional and unique per Space across non-terminal Tasks through the partial index `WHERE handle IS NOT NULL AND status NOT IN ('finished', 'failed', 'cancelled')`, so a handle is reusable after its prior Task finishes, fails, or is cancelled. Reserved routing names `owner`, `admin`, `all`, and `task` are rejected as `400 InvalidInput`. A Role name is at most 59 characters so the automatic `role:<name>` tag fits the 64-character tag bound; a Role's tags plus that automatic tag must fit the 64-tag Task bound.

### Task Coordination (global writers)

`TaskReceipt` carries `{ id, status, ownerWorkerId }` at commit. Read current state by ID after a write. Draft creation, edits, cancellation and takeover return this receipt directly. Submission nests it as `task` alongside `eligible`. Import returns receipts in input order as `tasks`, plus `eligibleTaskIds` and `clientRefToTaskId`. Replaying a key returns the original outcome even after later state changes. Detail, list and related reads expose the Task `status` as defined in the [Task model](task-model.md).

| Method & Path | Purpose |
| --- | --- |
| `POST /v1/tasks` | Submit one Task, authorizing execution (`Idempotency-Key` required). The body is a `TaskDefinition`; optional `role` resolves that Role at submit time (missing Role or `promptKey` is `400 InvalidInput`), optional `priority` (`high`/`normal`/`low`, default `normal`; see [Task Priority](task-model.md#task-priority)) is resolved from the Role when omitted, and optional `handle` is validated as 1–32 lowercase `[a-z0-9-]` starting/ending alphanumeric, with `owner`, `admin`, `all`, and `task` rejected as `400 InvalidInput`. The resolved definition is stored as an ordinary immutable snapshot. Returns `SubmitTaskResponse { task, eligible }`. Readiness rules are owned by [Task model — Submission and readiness](task-model.md#submission-and-readiness). |
| `POST /v1/tasks/drafts` | Create one Task as `draft` without authorizing execution (`Idempotency-Key` required). The body is a `TaskDefinition` in which `title` is required and `prompt` may be blank while the Task remains a manual draft. Returns `201` with a `TaskReceipt`. See [Task model — Draft Capture and Manual Trigger](task-model.md#draft-capture-and-manual-trigger). |
| `POST /v1/tasks/{id}/trigger` | Manually release an existing `draft` Task under its existing ID (`Idempotency-Key` required). Validates the executable definition and applies the ordinary dependency-readiness rule. Returns `TriggerTaskResponse { taskId, status }`; no successor Draft is created. See [Task model — Draft Capture and Manual Trigger](task-model.md#draft-capture-and-manual-trigger). |
| `PATCH /v1/tasks/{id}` | Partial pending edit of `PendingTaskUpdate` fields, including `dependencies`, on an unclaimed Task (`Idempotency-Key` required), merged inside the Hub transaction; returns a `TaskReceipt`. `role`, `parentTaskId`, `sourceTaskId`, and `clientRef` are immutable; `priority` is an ordinary editable field; `handle` may be set/cleared subject to the same validation and non-terminal per-Space uniqueness. See [Task model — Edits to an unclaimed Task](task-model.md#edits-to-an-unclaimed-task). |
| `POST /v1/tasks/{id}/cancel` | Cancel any non-terminal Task (`Idempotency-Key` required). The optional `reason` is at most 4 KiB; a longer value is `400 InvalidInput`. |
| `POST /v1/tasks/{id}/control` | Relay live `append`, `interrupt` (CLI: `pause`), or graceful `close` control to the claiming Worker's live native execution. See [Live Task control](#live-task-control). |
| `POST /v1/tasks/{id}/owner` | Take ownership of a Task (`Idempotency-Key` required); emits `task.owner_changed`. See [Authorization — Task ownership](authorization.md#task-ownership). |
| `POST /v1/task-bundles/import` | Atomically submit up to 100 Tasks with per-entry Role defaults and local `clientRef`/`@handle` resolution (`Idempotency-Key`). See [Task model — Task Bundle Import](task-model.md#task-bundle-import). |

Global writers use the Task management operations already defined by the [Task model](task-model.md). It does not introduce a separate dispatch or assignment API; Workers still claim queued Tasks, and `preferredWorkerId` remains a soft preference. Draft creation, editing, cancellation, manual trigger, and standalone Schedule management use Owner-tier or Admin authority and caller-scoped idempotency as the other Task writes.

A manual trigger returns:

```json
{ "taskId": "ABCDEFGHJKMNPQRS", "status": "queued" }
```

`status` is `queued` when every declared dependency condition is already satisfied, otherwise `held`. No successor Draft is created. Task scheduling fields (`repeat`, `triggerAtMs`, `repeatEverySeconds`) were removed; automatic release lives only in standalone Schedules.

### Standalone Schedules

Schedules are standalone records, not Tasks or Drafts. Global readers may inspect them; mutations require global writers; a Worker-tier credential receives a tier denial. `Schedule` carries `{ id, name, enabled, nextTriggerAtMs, repeatEverySeconds, createdByWorkerId, createdAtMs, updatedAtMs, definition }`, where `nextTriggerAtMs` and `repeatEverySeconds` are nullable.

| Method & Path | Purpose |
| --- | --- |
| `GET /v1/schedules` | Global readers; a `worker`-tier credential receives a tier denial. Returns `{ schedules: [Schedule] }`, ID-ordered. |
| `GET /v1/schedules/{id}` | Global readers; a `worker`-tier credential receives a tier denial. A malformed ID is `400 InvalidInput`, missing `404 NotFound`. |
| `POST /v1/schedules` | Create one Schedule with `{ name, definition, nextTriggerAtMs, repeatEverySeconds?, enabled? }` (`Idempotency-Key` required). Emits `schedule.changed`; a replay returns the original Schedule. |
| `PATCH /v1/schedules/{id}` | Edit `name`, `definition`, retime `nextTriggerAtMs` (number or null; retiming onto an already-recorded occurrence is `400 InvalidInput`), set/clear `repeatEverySeconds` (number or null), or pause/resume via `enabled` (`Idempotency-Key` required). Emits `schedule.changed`. |
| `DELETE /v1/schedules/{id}` | Remove the Schedule record and return `{ id, removed: true }` (`Idempotency-Key` required); created Tasks remain ordinary Tasks. Emits `schedule.changed`. |

Firing a due Schedule runs in one SQLite transaction that creates the Task (no Task owner assignment; creator provenance from the Schedule creator), records occurrence identity `(scheduleId, occurrenceAtMs)`, and advances or clears `nextTriggerAtMs`; a duplicate trigger recovery creates no second Task. A Schedule with an invalid template fails the transaction and creates no Task. A repeating Schedule advances to the first whole interval strictly after the firing time. A disabled Schedule is never due. See [Task model — Standalone Schedules](task-model.md#standalone-schedules).

### Admin Control Plane (`Authorization: Bearer <admin-token>`)

| Method & Path | Purpose |
| --- | --- |
| `POST /v1/enrollment-codes` | Issue a short-lived one-time Worker pairing code (`{ ttlSeconds?, suggestedWorkerId?, autoApprove? } -> { enrollmentCode, expiresAtMs, suggestedWorkerId?, autoApprove }`). `autoApprove` defaults to `false`; when `true`, redeeming this single code approves the newly paired Worker immediately without altering the Hub-wide `requireWorkerApproval` policy. The response echoes the optional `suggestedWorkerId` default (`null` when omitted) and `autoApprove`. |
| `POST /v1/workers/{id}/rotate` | Rotate a Worker's bearer credential (closes its active WSS session and preserves its permission tier). |
| `POST /v1/workers/{id}/revoke` | Revoke a Worker's credential and disconnect its active WSS session. |
| `PATCH /v1/workers/{id}` | Update any present `permissionTier` (`"worker" \| "owner"`), display `name`, or `draining` boolean, and return the stored values including `draining`. Admin-only; the `admin` tier cannot be assigned to a Worker. Each change appends one `worker.updated { workerId, changedFields }` event. |
| `PATCH /v1/settings/security-trust` | Admin updates the `requireWorkerApproval` boolean and receives the stored value. |
| `PATCH /v1/settings/runtime` | Admin updates any present runtime setting field (`archiveRetentionDays`, `mcpMode`, `mcpAllowAdminToken`, `mcpOAuthAllowedSubjects`, `mcpOAuthAllowedEmails`), or resets a field to its `hub.yaml` startup default by sending JSON `null`; omitted fields stay unchanged and at least one field is required. `archiveRetentionDays` must be positive, allowlists must not contain blank entries, and while `mcp.oauth` is configured the resulting two allowlists may not both be empty (`400 InvalidInput`). Returns the effective `RuntimeSettings` and emits a `settings.security_trust` settings invalidation so live SSE/MCP streams revalidate authority immediately. |
| `POST /v1/workers/{id}/approve` | Approve a pending Worker. Repeating approval for an approved Worker succeeds. A revoked Worker requires a new Pair. |
| `POST /v1/capabilities` | Add a capability `{ name, description }`; a duplicate name returns `409`. Admin-only. See [Authorization — Capability list](authorization.md#capability-list). |
| `DELETE /v1/capabilities/{name}` | Remove a capability; returns `409` while any non-terminal Task's `requiredCapabilities` contains it. Admin-only. See [Authorization — Capability list](authorization.md#capability-list). |
| `POST /v1/spaces` | Create a Space `{ id, name }`; duplicate id returns `409 SpaceExists`. Admin-only. See [Spaces](spaces.md). |
| `PATCH /v1/spaces/{id}` | Update a present `name`. Admin-only. |
| `DELETE /v1/spaces/{id}` | Delete an unreferenced Space and its Space Prompt and explicit grants. `general` returns `409 SpaceProtected`; any referenced Space returns `409 SpaceInUse`. Admin-only. |
| `PUT /v1/prompts/{id}` | Create or replace one scoped Prompt or named key with `{ text }`. Admin-only; a named key needs no target resource, and reserved or malformed IDs are `400 InvalidInput`. See [Scoped Prompts and Context](context.md#management). |
| `PUT /v1/roles/{name}` | Create or replace one static Role blueprint. Admin-only; `name` is a canonical slug in the path, `promptKey` (if set) must name an existing independent Named Prompt and `spaceId` (if set) must name an existing Space, else `400 InvalidInput`. Returns the stored `RoleRecord`. |
| `DELETE /v1/roles/{name}` | Delete one Role blueprint; absent is `404 NotFound`. Returns `{ name, removed: true }`. Existing Tasks created from the Role are untouched. Admin-only. |
| `DELETE /v1/prompts/{id}` | Delete one scoped or named Prompt; an unconfigured Prompt or key is `404`. Admin-only. |
| `GET /v1/webhooks` | Admin only. Merged static `hub.yaml` and dynamic SQLite webhooks, id-ordered: `{ webhooks: [WebhookRecord] }`. Each record carries `id`, `url`, `events`, optional `spaceId`/`taskId`/`workerId`, `enabled`, `hasSecret`, `hasBearerToken`, `headerNames` (sorted custom static header names; values are never returned), `source` (`static` or `dynamic`), and optional `createdAtMs`/`updatedAtMs` (`null` for static). It never returns secret, bearer-token, or custom header value material. A same-id static entry takes precedence over a SQLite row. See [Hub Outbound Webhooks](webhooks.md#configuration). |
| `GET /v1/webhooks/{id}` | Admin only. One sanitized `WebhookRecord` from either source. A malformed id is `400 InvalidInput`; missing is `404 NotFound`. |
| `POST /v1/webhooks` | Admin only. Create one dynamic SQLite webhook from `CreateWebhookRequest { id, url, events, spaceId?, taskId?, workerId?, enabled?, secret?, bearerToken?, headers? }` (default `enabled: true`; `headers` is an optional map of up to 2 custom static HTTP headers). Validation uses the same rules as static entries. Returns `201 WebhookRecord` with only `hasSecret`/`hasBearerToken`/`headerNames`; duplicate dynamic id is `409 WebhookExists`; an id present in static `hub.yaml` is `409 WebhookStaticConflict`; a full dynamic table is `409 WebhookLimitExceeded`. Changes take effect in the dispatcher immediately without restart. |
| `PATCH /v1/webhooks/{id}` | Admin only. Partially update one dynamic SQLite webhook from `UpdateWebhookRequest { url?, events?, spaceId?, taskId?, workerId?, enabled?, secret?, bearerToken?, headers?, headersPatch? }`; an absent field is unchanged and an explicit `null` clears an optional filter, `secret`, `bearerToken`, or `headers` (a non-null `headers` object replaces the stored custom header map). For incremental `headersPatch` precedence see [Webhook configuration](webhooks.md#configuration). Returns the updated sanitized `WebhookRecord`. Empty or invalid input is `400 InvalidInput`, missing is `404 NotFound`, and a static id is `409 WebhookStaticConflict`. |
| `DELETE /v1/webhooks/{id}` | Admin only. Delete one dynamic SQLite webhook and return `{ id, removed: true }`. Missing is `404 NotFound`; a static id is `409 WebhookStaticConflict`. The dispatcher stops using it immediately. |
| `POST /v1/webhooks/{id}/test` | Admin only. Synchronously send one `webhook.test` notification to the configured static or dynamic webhook `id` (including a disabled entry) with the unified Standard Webhooks body, headers, optional `Authorization: Bearer` header, optional `webhook-signature`, 10 s timeout, and transport policy, making exactly one attempt with no retries. Returns `200 WebhookTestResponse { webhookId, eventId, statusCode, latencyMs, error }`; a target failure is reported in this body with `error` set rather than as a Hub error. A malformed id is `400 InvalidInput`, an unconfigured id is `404 NotFound`, and authentication failures are `401`/`403`. See [Hub Outbound Webhooks — Connectivity test](webhooks.md#connectivity-test). |
| `GET /v1/event-subscriptions` | Admin only. Sanitized dynamic Remote MCP Events subscriptions, id-ordered: `{ subscriptions: [EventSubscriptionRecord] }`, where each record carries `id`, `principalKind` (`admin` or `oauth`), `principalId`, `eventName`, `filter` (camelCase optional `spaceId`/`taskId`/`workerId`), `callbackUrl`, `expiresAtMs`, and `revokedAtMs` (`null` while active). Includes expired and revoked rows; never exposes signing-key material. See [Unified Notifications — Remote MCP Events subscriptions](mcp-events.md#remote-mcp-events-subscriptions-events). |
| `DELETE /v1/event-subscriptions/{id}` | Admin only. Revoke one dynamic MCP Events subscription by id and return `{ id, removed }` (`removed: true` when this call stamped `revokedAtMs`, `false` when already revoked). A malformed id is `400 InvalidInput`; unknown is `404 NotFound`. Pending deliveries observe the revoked state before sending. The row is retained. |
| `GET /v1/webhook-deliveries` | Admin only. Read the bounded in-memory recent push delivery receipts (across static webhooks, dynamic webhooks, explicit tests, and dynamic MCP subscriptions), newest first, at most 50: `{ deliveries: [WebhookDeliveryReceipt] }`. Each receipt carries `eventId`, `webhookId`, `eventType`, `statusCode`, `attempts`, `latencyMs`, `timestampMs`, and `error`; it never includes a webhook secret, request body, target URL, or response body. The ring is cleared on Hub restart. See [Hub Outbound Webhooks — Delivery receipts](webhooks.md#delivery-receipts). |

### Worker Control & Reporting (Worker credential: `worker` or `owner` tier)

| Method & Path | Purpose |
| --- | --- |
| `GET /v1/worker/connect` | Authenticated Worker WSS upgrade endpoint. |
| `POST /v1/worker/claim` | Explicitly claim one `queued` Task for one Slot (`taskId`), or claim the next eligible queued Task when `taskId` is omitted. |
| `POST /v1/worker/claim-next` | Atomically claim the highest-priority eligible queued Task for one Slot; `200 { "claimed": null }` when none is eligible. |
| `POST /v1/worker/tasks/{taskId}/lifecycle` | Submit one ordered `LifecycleReport` (Begin, Rejected, Closing, Terminated, Settle, Finish) for a Task claimed by this Worker; returns a `LifecycleReceipt` with `duplicate`. |
| `POST /v1/worker/tasks/{taskId}/progress` | Report the latest Harness-authored Progress for one Round of a Task claimed by this Worker. |
| `POST /v1/worker/tasks/{taskId}/rounds/{number}/result` | Report the Round-owned Result text and/or normalized Usage for one Round of a Task claimed by this Worker; returns a `RoundResultReceipt`. |
| `POST /v1/worker/tasks/{taskId}/result` | Reconcile the Task-wide Markdown Result, or clear it, for a Task claimed by this Worker. |
| `GET /v1/worker/tasks/{taskId}/result` | Read the current Hub Result copy for this Worker's own Task (`myrlet result <task-id> --status` comparison; no write). |
| `POST /v1/worker/tasks/{taskId}/activity` | Upload Harness Activity items and the optional run facts for a Task claimed by this Worker. |
| `PUT /v1/worker/tasks/{taskId}/archive` | Publish a whole gzip stdout archive. |
| `PUT /v1/worker/tasks/{taskId}/deliverable/artifacts/{artifactId}` | Publish a whole Artifact. |
| `DELETE /v1/worker/tasks/{taskId}/deliverable/artifacts/{artifactId}` | Remove a pending or confirmed Artifact. |
| `PUT /v1/worker/tasks/{taskId}/deliverable/links/{linkId}` | Register the identified Link metadata. |
| `DELETE /v1/worker/tasks/{taskId}/deliverable/links/{linkId}` | Remove a Link. |

An API or Web principal is not accepted on Worker Control & Reporting routes. A pull Worker with no live WSS connection may omit `Myrlet-Connection-Id`; the Hub holds the per-Worker fence across the mutation and rejects the request with `409 StaleWrite` if a connection appears first. This lets `myrlet claim`, `myrlet progress`, `myrlet result`, `myrlet attach`, `myrlet link`, `myrlet settle`, `myrlet finish`, and `myrlet fail` operate directly over HTTP with `worker/credentials.json` and no local `worker/control.sock`. The Remote MCP Worker-execution tools apply the same rule: a live WSS connection rejects them with `409 StaleWrite`, and direct execution holds the per-Worker fence across the complete tool mutation.

## Live Task control

`POST /v1/tasks/{id}/control` (Owner-tier/Admin authority, or a Worker with `collaborate` on the Task's Space; no `Idempotency-Key` — `requestId` is the end-to-end idempotency key). `read` alone cannot control another live Task. The tagged body carries `operation: append` with required `message` and optional `afterRound`, `operation: interrupt` with only `requestId` and `operation`, or `operation: close` with only `requestId` and `operation`. An Interrupt on an already-`idle` Task is an idempotent local `accepted` without Worker relay; other unsupported states return `409 InvalidTransition`.

```json
{ "requestId": "req_7f3c", "operation": "append", "message": "Also update the changelog.", "afterRound": 2 }
```

```json
{ "requestId": "req_pause_1", "operation": "interrupt" }
```

```json
{ "requestId": "req_close_1", "operation": "close" }
```

- For `operation: "append"`, `message` is required, nonblank, and at most 64 KiB. Append while a turn is active always means the Harness-native Steer, and from Idle it starts the next native turn; there is no delivery field or mode choice, and neither the Worker nor the Hub buffers, replays, or deliberately downgrades a running Steer to a later turn. Claude Code's native `priority: "next"` queue is the explicit exception: if its active turn ends first, the Harness starts the next native turn in the same Session/Round. Accepted guarantees only native acceptance, never consumption or a new Round; Claude Code clients cannot know from accepted alone whether the active or next native turn in that Round consumes the input. `afterRound` is an optional compare-and-act guard enforced at the serialized Worker boundary: the append is accepted only when the open Round while running, or the most recently settled Round while idle, has that number. For `operation: "interrupt"` and `operation: "close"`, the request contains only `requestId` and `operation`; `message` and `afterRound` are not allowed. An undecodable body, an invalid `requestId`, or a blank/oversized `message` is `400` (`InvalidInput` for a shape the DTO accepts but validation rejects).
- Returns `200 TaskControlReply`:

```json
{ "taskId": "ABCDEFGHJKMNPQRS", "requestId": "req_7f3c", "operation": "append", "outcome": "accepted", "startsRound": true, "roundNumber": 3 }
```

The optional `roundNumber` is the actual running Round or the expected next Round; `startsRound` is `true` when an Append from Idle must open a new Round with an exact `requestId` match, and `false` when a Round is already open. A client correlates an idle-start request through `Round.requestId` and the durable claim `lastRejectedRequestId`; it never infers a new Round from a previous idle. An accepted Interrupt reply includes the interrupted Round number; an idempotent Interrupt on an already-Idle Task may omit it. Interrupt is accepted only for `running` (after native interruption and durable settlement) or `idle` (idempotent no-op); `starting`, `draft`, `queued`, `held`, `closing`, `finished`, `failed`, and `cancelled` return `409 InvalidTransition`. A confirmed Interrupt returns the Task to `idle` while retaining the claim, Slot and Session, regardless of completion policy. Close `accepted` acknowledges the graceful drain request, never Finish; Close applies to live executions under either policy. Cancel requests immediate termination and stays a separate operation.
- A Task that has no live claim answers `rejected` (`taskNotLive`); an Append whose `afterRound` no longer matches at the serialized boundary answers `rejected` (`roundMismatch`); a `process` Executor answers `unsupported` (`notInteractive`); an adapter without safe native interruption answers `unsupported` (`notSupported`); an offline claiming Worker answers `unavailable` (`workerOffline`). Interrupt timeout or a lost reply after possible native delivery is `uncertain`; it is never converted into success by a command-write ACK. An Append queued behind an unconfirmed Interrupt answers `rejected` (`interruptFailed`) without being relayed. The full outcome and `ControlReason` vocabulary is owned by [Worker protocol — Live Harness Control](worker-protocol.md#live-harness-control).
- There is no paused Task status, offline control queue, or separate resume operation. `myrlet pause` is the CLI name for `operation: "interrupt"`; the existing `myrlet append` resumes an interrupted live execution. Worker-reported transitions emit `task.lifecycle` and retain input correlation. `workerOnline` and `controlAvailable` are separate freshness observations and never encode a control replay. Appended messages appear in the Task's Activity timeline once emitted by the Harness. All operations act only on the same live Task execution; none restores or reuses another Task's native Session. An Append accepted while idle leaves the Task `idle`; the next Round begins only on actual execution evidence, moving directly from `idle` to `running` and never speculatively from Append acceptance.

## Claiming a Task

`POST /v1/worker/claim`

```json
{ "taskId": "ABCDEFGHJKMNPQRS", "slotId": "slot-1", "executorKind": null, "capabilities": ["shell"] }
```

- The body accepts optional `taskId`, `slotId` (default `slot-1`), `executorKind`, and claim-time `capabilities`; omitting `taskId` takes the claim-next path below. When no Task is eligible on that path the response is `200 { "claimed": null }`; otherwise the response is `ClaimTaskResponse`.
- The Worker credential identifies the claimant. When the Worker has a live WSS connection the request must carry the current connection token (`Myrlet-Connection-Id`); a missing or superseded token returns `409 StaleWrite`. A pull Worker with no live WSS connection claims in direct-HTTP mode with its Worker credential alone. See [Worker protocol — Current Connection](worker-protocol.md#current-connection).
- The Hub also requires Worker approval and the Task Space's `collaborate` grant. In the same transaction it rechecks: Task `queued` with every dependency condition satisfied, no existing claim for the Task, `slotId` within `slot-1`…`slot-N` (from the latest reported inventory), and no blocked Capability. Re-claiming an already claimed Task by another caller is `409 AlreadyClaimed`; a draining Worker still replays its existing unreleased claim below, while new claim admission remains refused.
- If `executorKind` is omitted the Hub resolves a compatible kind: the Task's soft `preferredExecutorName` when a named online `acp` instance matches it, else `preferredExecutorKind` when configured and compatible, else the Worker's first compatible configured kind; a preference never blocks a claim. A Process claim for manual completion or absence of a compatible kind is `409 InvalidTransition`, without committing the claim. The committed `executorKind` is `acp` for every named ACP instance; the claiming Worker selects the configured instance by the Task's soft name/model preferences.
- The claim commits the `task_claims` row, moves the Task to `starting`, and reserves the Slot. The single-writer transaction lets one racing claim win. A losing claimant receives `409 InvalidTransition` / `409 AlreadyClaimed`; a claim targeting a Slot that already holds an active claim receives `409 SlotOccupied`.
- Replaying the claim for a Task claimed by the same Worker and Slot returns the same committed claim response and Context until Finish releases the claim, including while the Worker is draining or after the Task becomes terminal (`cancelled` or `failed`), and even after a Space-grant revocation. Terminal Tasks remain `409 AlreadyClaimed` for every other caller. Direct claim admission by a draining Worker still refuses new Tasks. A different Worker or Slot cannot recover that claim.
- `POST /v1/worker/claim-next` (and `POST /v1/worker/claim` with no `taskId`) atomically claims the highest-priority eligible queued Task in claim order, matching the Worker's latest reported inventory or claim-time pull-Worker options: optional `slotId` (default `slot-1`), optional `capabilities`, and optional `executorKind` (default `claude` when no inventory was ever reported). A Worker with no reported inventory uses that synthesized inventory only for this claim; it is not persisted as a reported inventory. Space `collaborate` access, dependency readiness, capability/Executor compatibility, Slot range, and claim uniqueness are rechecked in the same transaction. If no Task is eligible the response is `200 { "claimed": null }`; if the Slot already holds this Worker's unreleased claimed Task, that claim is replayed instead, including while draining and after the Task becomes terminal, until Finish releases it. The response shape is otherwise the same `ClaimTaskResponse`.
- Returns `ClaimTaskResponse { taskId, slotId, executorKind, task, context }`. `task` contains the complete definition with explicit sibling IDs. The reply omits the read projection. The **first committed claim** reads the Hub Prompt, the Task's Space Prompt, and the claiming Worker's Prompt and captures them in the claim row in the claim transaction as one snapshot (`spaceId`, `workerId`, and the three optional texts). The fixed 192 KiB serialized `TaskDefinition` + snapshot budget is checked before the claim commits; a larger Context leaves the Task `queued` and returns `409 ContextSnapshotTooLarge`. A replayed claim returns the stored snapshot byte for byte even if a Prompt has since changed. It is delivered only here, to the claiming Worker; the captured snapshot never appears on Task reads, Task lists, the Snapshot, Worker inventory, or SSE payloads. See [Scoped Prompts and Context](context.md#claim-snapshot).

## Worker Lifecycle, Progress, Result, Activity, Deliverable, and Archive Reporting (HTTP)

Lifecycle, Progress, Result, Activity, Deliverable writes, and the raw archive are **HTTP-only** (not WSS frames). All Worker writes require the Worker's bearer token matching the Task's `claimedWorkerId`; when the Worker has a live WSS connection they also require the current `Myrlet-Connection-Id` token. A pull Worker with no live WSS connection writes in direct-HTTP mode with its Worker credential alone. A different or revoked credential returns `401` / `403`, and a superseded connection token returns `409 StaleWrite` (see [Worker protocol — Current Connection](worker-protocol.md#current-connection)). An older Progress observation stamp returns `409 StaleObservation`; it does not invalidate the current connection. The Hub keeps **one latest Progress per open Round**, one Task-wide Result, one row per `(taskId, seq)` for Activity, and bounded Artifact/Link metadata as defined by [Storage](storage.md#fixed-constants). There is no revision history or revision counter. The convergence rules are owned by [Harness integration — Result, Progress, and activity convergence](harness-integration.md#result-progress-and-activity-convergence).

### `POST /v1/worker/tasks/{taskId}/progress`

```json
{ "roundNumber": 2, "observedAtMs": 1764070000123, "progress": [{ "index": 1, "title": "Run tests", "status": "running", "estimateMin": 5 }] }
```

- `roundNumber` names the Round the snapshot belongs to. Progress is not nested in Settle. The Worker forwards the [validated report](harness-integration.md#progress-steps) and adds `observedAtMs` for write ordering. The Hub checks the HTTP body limit, envelope shape and wire types, authenticated claim ownership, current connection, `roundNumber`, and observation stamp. Full step validation runs once at the Worker boundary.
- Hub stores **one latest Progress snapshot per `(taskId, roundNumber)`**. A report for a Round that is not the Task's current open Round is rejected as stale rather than attributed to a later Round.
- An equal `observedAtMs` is a duplicate only for the same canonical document. Conflicts and older stamps return `409 StaleObservation`. A newer stamp advances the Round watermark even when content is unchanged.
- Returns `ProgressReceipt { taskId, roundNumber, acceptedAtMs, firstAcceptedAtMs, duplicate }`.
- The first accepted report for a Round sets immutable `firstAcceptedAtMs`. Even an all-pending snapshot proves only that the Harness has reported.
- Progress never changes Task status and remains accepted even after cancellation. A Task with no reported Progress for a Round has `null` Progress for that Round, never an invented empty plan.

### `POST /v1/worker/tasks/{taskId}/rounds/{number}/result`

```json
{
  "observedAtMs": 1764070042000,
  "text": "# Round output\n\n- one",
  "usage": { "inputTokens": 1200, "outputTokens": 340, "cacheReadTokens": 0, "cacheWriteTokens": 0, "reasoningTokens": null },
  "toolDurationMs": 42000,
  "toolCallCount": 8,
  "toolErrorCount": 1
}
```

- `number` is the positive Task-local Round number; the Round must already exist for this Task (`404 NotFound` otherwise). `observedAtMs` is the Worker-clock observation stamp shared by all optional fields.
- `text` is the Round Result, bounded to 64 KiB UTF-8 ([fixed constants](storage.md#fixed-constants)); it is not an Activity reference. `usage` is the normalized per-Round Usage. `toolDurationMs`, `toolCallCount`, and `toolErrorCount` are the observed per-Round tool metrics. Each group may be absent, an absent field leaves the stored value unchanged, and an unknown Usage or tool metric stays absent, never zero. The three tool fields are present together or all absent; `toolErrorCount <= toolCallCount`, tool metrics are accepted only for a settled Round (`409 InvalidTransition` while open), and a settled Round rejects `toolDurationMs` greater than its own observed duration.
- A newer `observedAtMs` replaces each present field, including after settlement. Equal stamps with different values also apply in this implementation. A supplied blank `text` clears it. An older stamp that would change a field returns `409 StaleObservation`; an identical observation at an equal or older stamp is a duplicate no-op. Claim ownership and current-connection fencing follow the Worker write rules above.
- Returns `RoundResultReceipt { taskId, roundNumber, duplicate }`; a changed report emits `task.lifecycle` with `{ taskId, roundNumber }`. This is not a lifecycle report and not an Activity upload: it never changes Task status, and a missing or failed report never blocks settlement or `finish`.

### Worker lifecycle reporting

`POST /v1/worker/tasks/{taskId}/lifecycle` replaces the former Finish route. It submits one ordered `LifecycleReport` produced by the Worker's serialized driver, never by a heartbeat or sampled observation:

```json
{
  "seq": 7,
  "observedAtMs": 1764070000600,
  "event": {
    "kind": "settle",
    "roundNumber": 2,
    "reason": "idle"
  }
}
```

- `seq` is the Task-local lifecycle sequence, starting at **1** and increasing by exactly one per report. `observedAtMs` is the Worker's observation time. The `event` object is internally tagged by `kind`; all wire names are `camelCase`:
  - `begin { roundNumber, requestId? }` — actual execution evidence opened that Round. Round 1 begins from `starting` or from zero-Round `idle` when accepted idle input actually starts after an initial rejection. A later Manual Round begins from `idle` and enters `running` directly. `requestId` is present only when a correlated append caused the new Round. Accepting an Append does not change Task status.
  - `rejected { requestId? }` — the input definitely did not start execution. No Round is created.
  - `closing` — the execution entered its graceful drain and accepts no new input.
  - `terminated { diagnostic }` — abnormal termination with no Round ever opened (latest Round number `0`), including a spawn failure or a launch that exited abnormally before Round 1 opened. `diagnostic` is the bounded readable failure observation (at most 2 KiB UTF-8) and is retained on the Task. No Round is created; the Task moves to terminal `failed` and its dependents stay `held`; a later `finish` releases the claim without changing `failed`. It is rejected once any Round has opened, including after a Round settled to `idle`, `closing`, or `interrupted` idle.
  - `settle { roundNumber, reason }` — one Round ended. `reason` is `idle`, `interrupted`, `closed`, `terminated`, `cancelled`, or `timeout`. A `terminated` settlement moves the Task to terminal `failed` and emits a `task.lifecycle` status-change invalidation with `enteredFailed: true`; a later `finish` releases the claim without changing `failed` and carries `enteredFailed: false`. The legacy Closing → failed `finish` transition also carries `enteredFailed: true`, so consumers can distinguish the actual entry into `failed` from later failed-state lifecycle hints. Settlement does not carry output, Usage, or Progress. Round Result and Usage are a separate Round-owned report (`POST /v1/worker/tasks/{taskId}/rounds/{number}/result`). Progress stays on its own route.
  - `finish` — handling and any unreleased claim may be released. `finish` is accepted only after an explicit settlement for an open Round; a live execution with an open Round cannot finish.
- The Hub validates authenticated claim ownership, current connection, sequence order, bounded diagnostics, and legal transitions. Claim ownership is independent of current Space grants: revoking a grant never blocks reporting or strands an existing claim. A `settle` with reason `idle` and a `finish` recompute dependent readiness, promote eligible `held` dependents to `queued`, and request Worker wakeup in the same transaction. A `settle` with reason `interrupted` changes the Task to `idle` but does not satisfy or promote `condition: idle` dependencies. A zero-round `terminated` report never promotes dependents. `seq` must be exactly the next expected value for the claim: a duplicate of the already-ACKed report with the same digest is idempotent, while a stale, gapped, or conflicting `seq`/digest is rejected (`409 StaleObservation` for an older or conflicting sequence, `409 InvalidTransition` for gaps) and enters no state.
- Returns `LifecycleReceipt { taskId, seq, duplicate }`. An exact retry of the most recently committed report returns `duplicate: true` without a second write.
- No telemetry is mandatory: a `begin`, `settle`, or `finish` is valid without Progress, Usage, or a Round output, and the Hub stores the missing value as absent rather than waiting or inventing one.
- Cancellation interaction: a confirmed task-local cancellation is terminal immediately, while cancelling live work retains its unreleased claim until `finish` confirms the process is gone. Already-ordered prior reports still drain and never override `cancelled`. `finish` sets `claimReleasedAtMs` only when the Worker proves the process group is gone or a definite no-launch is established. Cancellation answers remain a separate operation and are never encoded as a lifecycle event.
- The Hub never invents a lifecycle transition from a heartbeat, timeout, missing report, or stale reconnect. Heartbeat freshness proves only current-connection reachability and actionable idle; it never writes Task status or a Round boundary. Only `liveTaskIds` from usable interactive executions on the current connection define actionable idle, never a sampled state.
- The serialized driver checkpoints a transition locally before answering the control caller. Hub acknowledgement may arrive later. Waiters reread the correlated Round after invalidation or reconnect.
- On Task status, `starting | running | idle | closing` are live/claimed states. `starting` commits with the claim; `running` has an open Round; `idle` is between Rounds with usable control and holds accepted idle input until actual execution begins; `closing` drains accepted work. An auto-completion Task may close without ever exposing `idle`.

### `POST /v1/worker/tasks/{taskId}/result`

```json
{ "observedAtMs": 1764070000456, "text": "# Findings\n\n- one" }
```

- `text` is required and must be present. `Some(bounded Markdown)` (max 64 KiB per [Storage and configuration](storage.md#fixed-constants), non-blank) sets the value; explicit `null` states that a completed local recovery found **no Result** and clears any stored copy. An omitted `text` is `400 InvalidInput` and leaves the stored Result unchanged, so a truncated or malformed report can never clear it.
- Result writes carry `observedAtMs` like Progress; the Hub rejects a value older than the stored one, so a delayed write can never undo a newer value. The Worker keeps the stamp monotonic and persisted.
- The Hub keeps the latest value plus the SHA-256 of its exact text. An identical digest is a no-op (`duplicate: true`). Different content **replaces** the value — there is no write-once rule and no history.
- Accepted for a claimed, `finished`, `failed`, or `cancelled` Task. A `null` clear is only legitimate after the Worker has completed local recovery and confirmed absence or emptiness; an unreadable, unsafe, or partially written file must never be treated as absence. File classification is owned by [Harness integration — Progress and Result files](harness-integration.md#progress-and-result-files).
- Returns `ResultReceipt { taskId, recordedAtMs, resultSha256, cleared, duplicate }` and emits one `task.deliverable` invalidation event when it changes anything.
- A Result never changes Task status and is not a verdict. Hub stores it as the Task-wide Result; `GET /v1/tasks/{id}` exposes it in the Task's one Deliverable as `deliverable.result`, distinct from per-Round Results. Deliverable contents are **not** part of the Snapshot.

### `GET /v1/worker/tasks/{taskId}/result`

Returns `WorkerResultView { taskId, text, recordedAtMs, resultSha256 }` for the Task's own Worker so `myrlet result <task-id> --status` can compare the local copy with the Hub copy without writing either side.

### `POST /v1/worker/tasks/{taskId}/activity`

```json
{
  "run": {
    "executorKind": "claude",
    "model": "claude-…",
    "sessionId": "…",
    "startedAtMs": 1764070000000,
    "endedAtMs": 1764070060000
  },
  "items": [
    { "seq": 0, "roundNumber": 1, "kind": "message", "data": { "role": "assistant", "status": "completed", "text": "I will update the config." } },
    { "seq": 3, "kind": "toolCall", "data": { "status": "completed", "name": "Read", "output": "ok" } }
  ]
}
```

- **Upsert by `(taskId, seq)`**: store the complete latest [Activity item](#activity-item) at its sequence number. Worker projection and restart semantics belong to [Activity capture](harness-integration.md#activity-capture). Plain per-LLM-step `lifecycle` Turn `start`/`end` items are omitted from persistence; Session/Agent boundaries, `settled`, and Turn endings with retry/abort or a non-success stop reason are stored, and `stored` counts the persisted items accepted by the upload. Tool call output previews are bounded to the 4 KiB UTF-8 limit before persistence even when an uploaded item is unbounded, and one persisted `toolCall` `payload_json` is at most 8 KiB: JSON-escaping expansion re-shrinks the preview with one marker while preserving `originalBytes` (clearing `output` when only marker-less output fits); if non-output fields alone exceed the budget, the canonical `omitted` placeholder records the original encoded byte count and preserves Round attribution. Reasoning text previews are bounded to the 8 KiB UTF-8 limit before persistence even when an uploaded item is unbounded, and one persisted `reasoning` `payload_json` is at most 8 KiB: JSON-escaping expansion re-shrinks the text with one marker (clearing `text` when only marker-less text fits), then falls back to the canonical `omitted` placeholder when non-text fields alone exceed the budget.
- **First Hub receipt**: the Hub assigns `receivedAtMs` on the first successful insert of every new `(taskId, seq)`, using one commit time for all new rows in a batch. A Worker that supplies or attempts to override `receivedAtMs` receives `400 InvalidInput`. Later running/completed/incomplete updates, duplicate uploads, retries, reconnects and Hub restarts preserve the stored receipt. A historical row whose receipt is unknown stays unknown and is never backfilled from migration time, Task/Round timestamps or an SSE notification. An identical replay changes nothing, emits no invalidation and keeps the original receipt.
- **`run` is merged field by field** as it becomes known. `model` stays `null` when the Harness never emitted it; `executorKind` is `claude`, `codex`, `pi`, `acp`, or `process`. The run facts carry no `usage`; Usage is Round-owned and reported through `POST /v1/worker/tasks/{taskId}/rounds/{number}/result`.
- Activity items may carry optional `roundNumber` provenance as defined in [Harness integration](harness-integration.md#activity-round-provenance). Hub accepts a positive number from the claiming Worker without requiring the corresponding Begin to have arrived first; Activity and lifecycle reports may arrive in either order. An unresolved number does not create a Round; clients group only against known Rounds. A repeat of the same `(taskId, seq)` must preserve its original optional attribution; conflicting attribution is `400 InvalidInput` and must not overwrite the stored item. Read Round Result, Usage, and Progress independently from the Round routes; Activity itself is never filtered by Round, so callers filter client-side by each item's optional `roundNumber`.
- Activity never changes Task status and is **not** a verdict. It emits `task.activity` when Activity items change. The response is `ActivityUploadReceipt { taskId, stored, changed }`.
- Activity is best effort. An upload may be missing or out of order. `after` is exclusive and `nextSeq` continues from the last returned item. The encoded item page is limited to 2 MiB or one complete item and the requested item count. Refresh from the start to observe earlier updates. `seq` remains the sole ordering and pagination key even when items share one receipt time or source clocks disagree.

#### Activity item

`ActivityItem` carries `seq`, a tagged `kind` and its `data`, and optional `roundNumber`, `parentSeq`, `sourceId`, `sourceType`, `sourceSubtype`, `timestampMs` and read-only `receivedAtMs`. `timestampMs` is the native source event time in Unix milliseconds; `receivedAtMs` is the Hub-assigned first-receipt time in Unix milliseconds. Omitted or null means unknown for each optional field, and neither time changes ordering or `durationMs`. Omitted or null `roundNumber` means unknown. The [Rust enum](../../crates/protocol/src/activity/item.rs) defines `lifecycle`, `message`, `reasoning`, `toolCall`, `backgroundTask`, `notification`, `error`, `output`, `unknown` and `omitted`. A tool carries native `name`, `status`, optional normalized `category` (`shell`, `read`, `edit`, `write`, `mcp`, or `other`; absent means unknown), optional `input`, `output`, `isError`, `durationMs` and `progress`; an `output` longer than 4 KiB UTF-8 bytes is stored as a UTF-8-safe head+tail preview with `truncated: true` and `originalBytes`, and the serialized item is bounded to 8 KiB as specified under `POST /v1/worker/tasks/{taskId}/activity`. A reasoning item's optional `text` longer than 8 KiB UTF-8 bytes is stored as a UTF-8-safe head+tail preview with an explicit truncation marker, and its serialized item is bounded to 8 KiB under that same route. The `output` kind carries a real (non-Assistant) final output as `data.text`, bounded by the Activity text limit; it is not a Round Result reference. The `omitted` payload reports `omittedBytes`. Read original output via the [raw archive](#raw-task-archive).

### Worker resource metrics

The Worker heartbeat carries an optional `metrics` field with one bounded sample envelope ([Worker protocol — Worker resource metrics](worker-protocol.md#worker-resource-metrics)). The Hub keeps only the latest accepted sample per connected Worker in memory, stamped with `acceptedAtMs` on ingestion; it never trusts the Worker for that stamp. A delayed older `sampleSeq` never moves the latest snapshot backwards, and an invalid sample is a protocol error.

- **No HTTP metrics route and no history**: there is no `POST /v1/worker/metrics` write route, no `GET /v1/workers/{id}/metrics/history`, no `worker_metric_samples` table, no retention sweep, and no `worker.metrics_reported` event.
- **Connection-scoped snapshot**: Worker list, Worker Detail, and the Global Snapshot expose only the latest sample record and freshness. Connection loss, replacement, or Hub restart forgets the snapshot so the next read is `neverReported` until the Worker reports another heartbeat sample. Collection continues with no browser or client connected.
- **Freshness**: reads project `fresh`, `stale`, or `neverReported` from `acceptedAtMs` and the fixed freshness budget. See [Worker protocol — Worker resource metrics](worker-protocol.md#worker-resource-metrics).

### Deliverable Artifact and Link reporting

The Task detail response exposes one Deliverable object as defined by [Deliverables](deliverables.md). The Task-wide Result continues to use the Result routes above; per-Round Results are read through the Round routes and are not part of the Deliverable. Artifact and Link metadata use the Worker-only routes in the route table. Deliverable writes are accepted from the claiming Worker for claimed, `finished`, `failed`, or `cancelled` Tasks; they never reopen the Task or change its status. This allows a pending upload or Link operation to finish after the Harness exits. Artifact and Link registration accept optional `sourceRoundNumber` (positive Task-local number; absent means unknown), preserved on retries and returned in the corresponding metadata. A supplied Round must exist on the same Task, whether open or settled. If the local Begin has not reached Hub yet, the Worker retains the pending intent until it can be accepted; this never gates lifecycle. Provenance does not grant authorization.

#### Artifact upload

`PUT /v1/worker/tasks/{taskId}/deliverable/artifacts/{artifactId}` takes the complete binary file as `application/octet-stream` with URL-encoded query parameters `name`, optional `mediaType`, `sizeBytes`, lowercase hex `sha256`, and optional `sourceRoundNumber`. An empty file has an empty body and the SHA-256 of zero bytes. The receipt is `{ taskId, artifactId, confirmed: true }`.

Both Artifact and archive PUTs require the claiming Worker and the [current-connection fence](worker-protocol.md#current-connection), including the no-connection Pull path. The Hub bounds the incoming stream, stages it privately and verifies content outside the database writer, then fences the publishing transaction against connection replacement. Retry the same whole object after a transfer failure or lost receipt. An ID cannot refer to different content or provenance. A failed verification never publishes metadata or a download. Downloads keep the [full Task read boundary](authorization.md#task-read-visibility). Delete by ID with the corresponding Worker DELETE route.

#### Link registration

Register Link metadata with:

~~~json
PUT /v1/worker/tasks/{taskId}/deliverable/links/{linkId}
{
  "title": "Pull request",
  "url": "https://github.com/org/repo/pull/123",
  "sourceRoundNumber": 2
}
~~~

- The Worker generates the opaque Link ID. The URL must be an absolute HTTP(S) URL; the optional title and URL obey the fixed bounds in [Storage](storage.md#fixed-constants).
- Repeating the same ID and metadata is idempotent. Reusing an ID with different metadata (including provenance) returns `409 LinkConflict`.
- `DELETE /v1/worker/tasks/{taskId}/deliverable/links/{linkId}` removes the Link. Link PUT returns `LinkRegistrationReceipt { taskId, linkId }`; both Worker Link and Artifact DELETE return `204 No Content`. These are Hub responses, not a socket `LocalReply`: `localReceipt` alone does not imply `hubConfirmed`.
- Links store metadata only. Hub never fetches, proxies, mirrors, or caches the linked resource.

#### Errors and invalidation

- `400 InvalidInput` — invalid Artifact filename/media-type metadata or invalid Link URL/title.
- `404 NotFound` — missing Task outside the caller's visibility, or an Artifact that is absent or not yet confirmed.
- `409 ArtifactConflict` — an Artifact ID is reused with different metadata or bytes.
- `409 ArtifactVerificationFailed` — final byte length or SHA-256 does not match the registration.
- `409 ArtifactLimitExceeded` / `409 LinkLimitExceeded` — the per-Task collection limit is reached.
- `413 ArtifactTooLarge` — a file or aggregate Task total exceeds its fixed size bound.
- `409 LinkConflict` — a Link ID is reused with different metadata.

Any change to the Task Result, Artifact metadata, or Link metadata emits `task.deliverable { taskId }`. This includes Result-originated changes and Result clears; the payload has no source-specific fields. Round settlement and Round Result changes emit `task.lifecycle` instead. The event is an invalidation hint; clients refresh Task detail. Activity item changes continue to emit `task.activity`. Event payloads never contain Result text, Link URLs, Artifact metadata, or Artifact bytes.

### Raw Task archive

`PUT /v1/worker/tasks/{taskId}/archive` takes one complete gzip stream as `application/octet-stream`. URL-encoded `rawLength` and `rawSha256` describe the uncompressed bytes. The Worker sends no outbound control records in this file. The Hub stages the private stream under `hub/archives/`, verifies it outside the writer permit, atomically renames it to `hub/archives/<taskId>.gz`, and commits only metadata to SQLite. On success the response is `{ taskId, confirmed: true }` and the Hub invalidates `task.archive`. A conflicting verified archive returns `409 ArchiveConflict`. A malformed stream, trailing bytes, or mismatched length or digest returns `409 ArchiveVerificationFailed`. Limits are in [storage](storage.md#fixed-constants).

`GET /v1/tasks/{id}/archive` streams the exact uncompressed bytes from the verified archive file, including non-JSON output and an unterminated final line. Missing, pruned, or corrupt content returns 404. Both download routes set `Content-Length` and a quoted SHA-256 `ETag`.

## Global Snapshot

`GET /v1/snapshot` is available to global readers and builds a consistent read from Hub SQLite and in-memory Worker connection state without calling Workers synchronously. It returns:

- `generatedAtMs`, `tasksTruncated`, and `totalTasks`; Task summaries stop at the Snapshot page bound of 500 per [Storage and configuration](storage.md#fixed-constants). There is no independent schema version.
- connected/disconnected Workers with approval status, permission tier, Hub-stored `name`, inventory (`slots`, `capabilities`, ordered `executors` with their advisory `models`, optional display-only `osFamily` with `null` when missing or undetected, and the derived `unknownCapabilities` list), observation timestamps, and a `metrics` projection carrying only the latest accepted resource sample plus `freshness`. The Snapshot never embeds raw metric history and never calls a Worker. The Snapshot is a bounded, potentially stale **observation** read model, not a concurrency authority;
- Task summaries (`status`, hierarchy, `spaceId`, the stored submit-time `role` name or `null` when none, structured `dependencies` `{ taskId, condition }`, `blockedBy` with condition, claim summary, the derived `rounds` `RoundStats`, `claimReleasedAtMs`, `workerOnline`, `controlAvailable`, `activityCount`, and the lifecycle stamp `archivedAtMs`). The full Task record additionally carries `lastRejectedRequestId`. Summaries never carry Activity item bodies, Round Progress or Result text, Deliverable contents or metadata, or any claim-captured context. A Task without a Role exposes `role: null`; the summary never infers one from Worker identity or tags.

The archival maintenance sweep writes only the `archivedAtMs` lifecycle stamp; it is not a Task status transition and emits no invalidation event. A long-lived client learns a newly archived stamp on its next Snapshot refresh.

Snapshot is purely observational and never reserves capacity.

## Hub operations statistics

`GET /v1/stats` is a lightweight, read-only operational overview for global readers. It keeps no new table and no counter state: every field is computed from the existing `tasks` and `workers` rows plus the in-memory live-connection map, so it cannot drift from the authoritative store.

```json
{
  "generatedAtMs": 1764070000500,
  "workers": { "online": 2, "offline": 1, "pendingApproval": 1 },
  "tasks": { "draft": 1, "held": 3, "queued": 1, "starting": 0, "running": 2, "idle": 1, "closing": 0, "finished": 40, "failed": 1, "cancelled": 4 },
  "totals": { "tasks": 51 },
  "queued": { "count": 1, "oldestQueuedForMs": 42000, "dependencyReady": 1 }
}
```

- `workers.online` counts live connections; `workers.offline` is enrolled minus online; `workers.pendingApproval` counts approved-pending Workers regardless of connectivity.
- `tasks` counts Tasks per stored status, including `draft` and `failed`; `totals.tasks` is their sum.
- `queued` summarises only the `queued` backlog; drafts are never counted there. It reports `count`, `oldestQueuedForMs` (time since the oldest `queued` Task was created, `null` when none; time spent `held` before queuing is included because no queue-entry timestamp is stored), and `dependencyReady` (queued Tasks whose declared dependency conditions are all satisfied: `finished` or a durable idle Round). `dependencyReady` is only the dependency condition: it deliberately ignores Worker connectivity, approval, Slots, and capability fit, so it is never a claimability verdict. The backlog is computed from stored state; it is an observation, not a scheduling promise.

## Usage and latency statistics

`GET /v1/stats/usage` is a read-only usage and latency aggregation for global readers. Like `GET /v1/stats`, it adds no table and keeps no counter state: every value is computed from the existing `tasks`, `task_claims`, and `task_rounds` rows, so it cannot drift from the authoritative store.

The route accepts two optional query parameters, each at most once; an unknown or repeated parameter is `400 InvalidInput`:

- `spaceId` restricts the cohort to Tasks in that Space (a syntactically valid unknown Space yields an empty cohort, not `404`). A malformed Space ID is `400 InvalidInput` with `param: "spaceId"`.
- `since` accepts either a positive duration (`500ms`, `45s`, `30m`, `24h`, `7d`, `2w`) resolved against the Hub clock, or an RFC3339 timestamp (for example `2026-12-18T00:00:00Z`). A malformed value is `400 InvalidInput` with `param: "since"`. The resolved absolute lower bound is echoed as `sinceMs`.

`sinceMs` selects the **Task cohort** by `created_at_ms >= sinceMs`; with no `since`, the cohort is unrestricted. Task counts, Rounds, tokens, durations, and both breakdowns are computed over that same cohort.

```json
{
  "generatedAtMs": 1764070000500,
  "sinceMs": 1763983600500,
  "spaceId": null,
  "tasks": { "total": 51, "finished": 40, "failed": 1, "cancelled": 4 },
  "rounds": {
    "total": 88,
    "durationMs": { "median": 120000, "p90": 300000, "max": 900000 },
    "toolDurationMs": 4200000,
    "toolCallCount": 512,
    "toolErrorCount": 17,
    "toolLatencyShare": 0.31,
    "toolErrorRate": 0.033203125
  },
  "tokens": {
    "inputTokens": 1000,
    "outputTokens": 500,
    "cacheReadTokens": 3000,
    "cacheWriteTokens": 100,
    "reasoningTokens": 15,
    "cacheHitRate": 0.75
  },
  "models": [
    {
      "model": null,
      "executorKind": "pi",
      "tasks": 12,
      "settledRounds": 18,
      "medianDurationMs": 120000,
      "tokens": {
        "inputTokens": 1000,
        "outputTokens": 500,
        "cacheReadTokens": 3000,
        "cacheWriteTokens": 100,
        "reasoningTokens": 15,
        "cacheHitRate": 0.75
      }
    }
  ],
  "workers": [
    {
      "workerId": "0000000000000000",
      "tasks": 12,
      "tokens": {
        "inputTokens": 1000,
        "outputTokens": 500,
        "cacheReadTokens": 3000,
        "cacheWriteTokens": 100,
        "reasoningTokens": 15,
        "cacheHitRate": 0.75
      }
    }
  ]
}
```

- `tasks.total` counts every Task in the cohort regardless of status; `finished`, `failed`, and `cancelled` are its terminal-state distribution. The counts need not sum to `total` because non-terminal Tasks remain in `total`.
- `rounds.total` counts every Round belonging to cohort Tasks, open or settled. `rounds.durationMs` is computed only from settled Rounds, using the observed Worker-clock duration `endedAtMs - startedAtMs` (negative skew treated as zero) and the nearest-rank method: `median` is p50, `p90` is p90, and `max` is the largest. Each is `null` when no cohort Round is settled.
- `rounds.toolDurationMs`, `rounds.toolCallCount`, and `rounds.toolErrorCount` sum reported tool metrics over settled Rounds in the cohort; each stays `null` when no such Round reported it, while an observed zero stays zero. `rounds.toolLatencyShare` is summed `toolDurationMs` divided by the summed duration of those reporting settled Rounds, clamped to `0..=1` and `null` when unknown or the denominator is zero. `rounds.toolErrorRate` is `toolErrorCount / toolCallCount` and `null` when unknown or the call count is zero.
- `tokens` sums each normalized usage counter across the cohort's Rounds. Unknown is not zero: a counter stays `null` when no Round reported it, while an observed zero stays zero. `cacheHitRate` is `cacheReadTokens / (inputTokens + cacheReadTokens)`, a ratio in `0..=1`; it is `null` when either counter is unknown or the denominator is zero.
- `workers` is ordered by `workerId` and contains only Workers with at least one claimed Task in the cohort. `tasks` counts the cohort Tasks whose committed claim belongs to that Worker (unclaimed Tasks are not attributed, so per-Worker task counts can sum to less than `tasks.total`); `tokens` uses the same token aggregation over Rounds belonging to those claimed Tasks, reusing the same unknown/zero and cache-hit-rate rules.
- `models` groups the same claimed Tasks across Workers by the Run record's observed `model` and the claim's `executorKind`, ordered by model (`null` first) then Harness. A missing or blank model is `null` (shown as `unknown`), never inferred from routing preferences. Each Task counts once, including those without Rounds. `settledRounds` and `medianDurationMs` use only settled Rounds and the same duration rules as above; `tokens` uses all Rounds and the same rules as `workers`.
- An empty store or empty cohort returns zero counts, `null` unknown token/percentile/tool fields, and empty `workers` and `models` arrays.

## Prometheus metrics

`GET /metrics` is a read-only Prometheus exposition for global readers, authorized by the same global-reader credential rule as `GET /v1/stats`. It returns `200` with `Content-Type: text/plain; version=0.0.4; charset=utf-8`; unsupported methods answer `405` with `Allow: GET, HEAD`. Every value is computed from existing rows and the in-memory live-connection set; no counter state or table is added.

| Metric | Type | Meaning |
| --- | --- | --- |
| `myrlet_workers_online` | gauge | Number of Workers with a live Hub connection. |
| `myrlet_tasks{status="..."}` | gauge | Number of Tasks by current status; one series is always emitted for each of the ten status tokens. |
| `myrlet_tasks_finished_total` | counter | Number of Tasks in terminal `finished` state. |
| `myrlet_tasks_failed_total` | counter | Number of Tasks in terminal `failed` state. |
| `myrlet_rounds_total` | counter | Total number of durable Rounds. |
| `myrlet_tokens_input_total` | counter | Sum of reported non-cached input tokens. |
| `myrlet_tokens_output_total` | counter | Sum of reported output tokens. |
| `myrlet_tokens_cache_read_total` | counter | Sum of reported cache read tokens. |
| `myrlet_tokens_cache_write_total` | counter | Sum of reported cache write tokens. |

The only label is `status` on `myrlet_tasks`, always one of the ten fixed Task-status tokens. The exposition carries no Task, Worker, Space, Session, model, or other per-entity label, and no Task or Worker identifier, title, prompt, URL, filesystem path, credential, token, or secret. Because Prometheus exposition has no unknown value, a token counter with no observed usage reports `0`; the JSON usage statistics keep the unknown-versus-zero distinction.

## Operator Inbox

[Inbox authority](authorization.md#inbox-authority) applies to all routes. Global readers read the shared Inbox and receive its invalidations; an ordinary Worker-tier principal cannot read it and receives `403 Forbidden`. The shared Inbox is the `WHERE in_inbox = 1` view of the unified `messages` table ([Space Chat](#space-chat)). `POST /v1/inbox` accepts `{ markdown, taskId, decision? }`; `markdown` and `taskId` are required and `taskId` must name a Task the authenticated sending Worker claimed, for Owner-tier senders as well. It writes the unified row with `senderKind: task`, `spaceId` from the originating Task, `inInbox: 1`, and `visibility: inbox_only`, so legacy Inbox messages stay out of Space Chat. The sender chooses the intent explicitly: absent `decision` creates a notice; present `decision: { choices }` creates a decision request, with an empty `choices` array expressing a free-text question. Never infer intent from Markdown or Task status. Choices are immutable, at most 16, with unique stable IDs matching `[A-Za-z0-9_-]{1,32}` and nonblank labels up to 256 UTF-8 bytes. The Hub records `senderWorkerId` from the credential, rejects caller-supplied identity or unknown fields, and requires `Idempotency-Key`. Inbox messages are immutable after creation: replacing or appending Markdown is removed and unknown PATCH fields are rejected. Content must be nonblank and at most 64 KiB UTF-8.

`PATCH /v1/inbox/{id}` accepts exactly one of `{ read }` (boolean), the Admin-only shared read marker, or `{ withdraw: true }`, which retires an unanswered decision request without fabricating an answer. Withdrawal is allowed only for the active Worker credential whose ID is the message's immutable `senderWorkerId`; it rejects notices (`400 InvalidInput`) and answered requests (`409 InboxAlreadyAnswered`), and repeating an already-withdrawn withdrawal returns the existing message without changing `withdrawnAtMs`. Withdrawal does not delete the message or alter the shared read marker. `PATCH` requires `Idempotency-Key`. Each write returns the committed message; replaying an authorized write returns its original response without changing anything or publishing another mutation.

`GET /v1/inbox/{id}` returns `{ id, senderWorkerId, taskId, markdown, createdAtMs, readAtMs, decision?, answer?, withdrawnAtMs? }`. `taskId` is the originating Task sender and `senderWorkerId` its immutable Worker attribution; both are non-null and only `readAtMs` is nullable among the original fields. `decision`, `answer`, and `withdrawnAtMs` are omitted when absent. `decision` is `{ choices }`; `answer` is `{ choiceId?, text?, answeredBy, answeredAtMs, appendResult }` with exactly one of `choiceId` or `text`. `answeredBy` is `{"kind":"admin"}` or `{"kind":"worker","workerId":"…"}`, preserving the submitting principal's attribution. `appendResult` is the ordinary `TaskControlReply` from the originating Task Append. A decision is pending exactly while `decision` is present and both `answer` and `withdrawnAtMs` are absent; reading or marking a message unread never reopens or clears it. There is no `updatedAtMs`. `GET /v1/inbox` accepts `limit` (1–50, default 20) and opaque `cursor`, returning `{ messages, nextCursor }` in descending `(createdAtMs, id)` order with a null final cursor. The [encoded page bound](storage.md#fixed-constants) can shorten a page. Reads do not mark messages. Re-fetch visible pages on connection or Admin/Owner `inbox.changed` with empty payload after commit. The Snapshot contains no messages. Render Markdown and labels as untrusted input and resolve Task titles with separate authorized reads, falling back to the Task ID when a title is unavailable; show the sending Worker name or short ID and never infer either identity from Markdown, the current assignee, or a parent Task.

`POST /v1/inbox/{id}/answer` (global writer, `Idempotency-Key`) accepts exactly one of `{ choiceId }` (must equal one of the original decision's choices) or `{ text }` (nonblank and at most 60 KiB UTF-8; free text is always accepted, including when choices are offered). It records at most one durable answer per message and forwards it once to the immutable originating Task `taskId` through the existing live Task `append` control operation, using the request-associated append `requestId` `inbox_<messageId>` and a nonblank plain-text message that identifies the Inbox message ID, the responder (Admin or Worker ID), and the chosen choice ID plus label or the free text. The recorded `appendResult` is the ordinary `TaskControlReply` (`accepted`, `rejected`, `unsupported`, `unavailable`, or `uncertain`); acceptance never proves consumption or new work, and a recorded answer never confirms that the requested work happened. The original `taskId` is used regardless of current Task state: a closed or non-live Task surfaces the existing control outcome and is never reopened. No offline queue, requeue, or automatic Append retry is added. Preflight, Append relay, and answer recording are serialized per `(caller, operation, Idempotency-Key)` as well as per message, so a conflicting key reuse across different messages is rejected before any Append is sent. Authorization and responder attribution are fixed before forwarding; once the Append has been relayed, its recorded outcome is committed even if the caller's credential or tier changes while the reply is pending, so an accepted input cannot be silently discarded. The answer route bounds request body reading separately from the post-body answer phase; once preflight succeeds, the relay-and-record task keeps the per-message and idempotency gates and its command permit until the recorded outcome is committed even if the HTTP request timeout or a client disconnect drops the response, so a same-key retry waits for that commit and replays it without sending another Append. Same key and body replays the original committed message without another Append; same key with a different request is `409 IdempotencyConflict`; a different answer or key after one is recorded is `409 InboxAlreadyAnswered`; answering a withdrawn request is `409 InboxWithdrawn`; answering a notice or an unsupported choice is `400 InvalidInput`. An `uncertain` outcome is stored and returned, never silently replayed. Replays still require current authorization.

`GET /v1/inbox/summary` (global reader) accepts `limit` (1–100, default 50), opaque `cursor`, and optional exact `spaceId`, returning `{ tasks, nextCursor }` ordered by ascending `taskId`, where each entry is `{ taskId, pendingDecisionCount, unreadNoticeCount }`. It aggregates all matching Inbox messages rather than one ordinary Inbox page, includes only Tasks with at least one pending decision or unread notice, and never includes message bodies. A notice never contributes to `pendingDecisionCount`; `unreadNoticeCount` counts only unread notices. `spaceId` filters before grouping and paging; a valid unknown Space yields an empty page and a malformed value is `400 InvalidInput`. This bounded projection lets a Task card identify a pending decision even when the request message is beyond the first ordinary Inbox page, and the shared Inbox locates the same request through ordinary pages or `GET /v1/inbox/{id}`.

## Space Chat

Space Chat is the `WHERE space_id = ? AND visibility = 'space'` view of the unified [`messages` table](storage.md#tables) ([Collaboration — Space Chat and Unified `messages`](collaboration.md#space-chat-and-unified-messages)). Its audience is global readers and Workers holding `read` or `collaborate` on that Space; an unentitled Worker receives `404` (concealed), and a missing Space is `404`. Space Chat is never automatically injected into Task Context. It is a collaboration surface, not Task submission: a message with no task mention wakes nothing, while an explicit `@task:<id>`, `@role:<name>`, or `@<handle>` target on a live Task is forwarded through the ordinary Task `append` control path, which can wake the Task and start its next Round from idle; it never creates a Task or directly changes Task status.

`POST /v1/spaces/{spaceId}/messages` requires `Idempotency-Key` and accepts `{ markdown, fromTaskId?, decision? }` with nonblank Markdown up to 64 KiB. Authentication always precedes body parsing. A Task sender must supply `fromTaskId` naming a Task whose claim is active for the authenticated Worker and whose status is claimed (`starting`, `running`, `idle`, or `closing`), and the Worker must currently hold `collaborate` on the path Space; a cross-Space or inactive Task is concealed as `404`. Without `fromTaskId`, an API global writer or Web Admin posts as `senderKind: admin` and an Owner-tier Worker posts as `senderKind: owner`; an ordinary Worker-tier credential receives `403`. A `decision` payload requires a Task sender. The Hub fixes sender attribution from the authenticated credential and rejects caller-supplied identity fields.

Mention parsing is deterministic over `@task:<id>`, `@role:<name>`, `@<handle>`, `@owner`, and `@admin`, ignoring fenced code blocks and inline backtick spans; `@all` is rejected with `400 InvalidInput`, invalid `@task:` IDs and invalid `@role:` names are rejected, repeated identical targets are deduplicated, and one message accepts at most five unique mention targets. Handles resolve to the non-terminal Task in the same Space, or to the most recent terminal Task with that handle for a `skipped_finished` receipt. `@role:<name>` resolves to the Space's live Task for that Role (`running` or `idle` only), preferring the most recently updated Task when several qualify (ties: newest creation time, then highest Task ID); with no qualifying Task it records `rejected`. Routing rules:

1. **No mention:** `deliveries: []`; no Task is nudged. A notice stays out of the Inbox, but a Task decision request sets `inInbox: true` even without a mention.
2. **Task target (`@task:<id>`, `@role:<name>`, or `@<handle>`):** a missing or out-of-Space target records `rejected`; a `finished`, `failed`, or `cancelled` target records `skipped_finished`; a non-live non-terminal target records `rejected`; a `@role:<name>` with no `running` or `idle` Role Task records `rejected`. A live target (`starting`, `running`, `idle`, or `closing`) is forwarded through the ordinary live Task `append` control path — waking the Task and starting its next Round when it is idle — with deterministic `requestId` `chat_<messageId>_<targetTaskId>` and a Hub-verified provenance header prepended to the Markdown (`[from task:<id> (@<handle>)]` when the sender Task has a handle, `[from task:<id>]` without one, `[from owner worker:<workerId>]` or `[from admin]` for a standalone sender). The receipt is `appended` only for an `accepted` control reply and `rejected` otherwise, carrying the attempted `requestId`. A lightweight in-memory anti-ping-pong guard allows at most five task-to-task mentions per unordered Task pair within ten seconds; later attempts record `rate_limited` without relaying, and a Hub restart clears the guard. A forwarded message that would exceed the 64 KiB control message bound records `rejected` without relay.
3. **Owner attention (`@owner` / `@admin`):** for a Task sender it records an `inbox` receipt and sets `inInbox: true` on the same row; a Task decision request also sets `inInbox: true`. Admin and standalone Owner senders never set `inInbox` and record an `attention` receipt as a global Owner attention signal rather than `rejected`. No Owner process is woken automatically, and existing one-shot decision answer semantics remain unchanged: a chat row with `inInbox: true` can be answered through `POST /v1/inbox/{id}/answer` and appears with its answer in both views.

The committed response is the Space Chat message record `{ id, spaceId, senderKind, senderWorkerId?, taskId?, markdown, createdAtMs, decision?, answer?, withdrawnAtMs?, mentions, deliveries, inInbox, visibility }`, where `senderKind` is `task`, `owner`, or `admin`, `deliveries` entries are `{ target, outcome, requestId? }` with outcome `appended`, `skipped_finished`, `inbox`, `attention`, `rate_limited`, or `rejected`, and `visibility` is `space`. A Task sender with no live relay completes in one durable create; when live Appends are relayed, preflight and the relay-and-record phase are bounded like the Inbox answer route and a same-key retry replays the committed message without sending another Append. Same key and different body or path Space is `409 IdempotencyConflict`. Space Chat writes with `inInbox: true` or an `@owner`/`@admin` mention publish `inbox.changed` after commit so Owner attention and SSE subscribers observe the signal; passive Space Chat writes publish no Inbox invalidation.

`GET /v1/spaces/{spaceId}/messages` accepts `limit` (1–50, default 20) and opaque `before` (the previous page's `nextCursor`), returning `{ messages, nextCursor }` in descending `(createdAtMs, id)` order with a null final cursor; the [encoded page bound](storage.md#fixed-constants) can shorten a page. Only `visibility = 'space'` rows for that Space are returned; `inbox_only` rows never appear. Reads do not mark messages and are never auto-injected into Task Context.

## Live invalidation

`GET /v1/events` opens an authenticated live SSE subscription. On every open, including reconnect, fetch `GET /v1/snapshot` and refresh visible detail and Activity queries. Coalesce hints by resource and repeat a read if a change arrived during it; the full contract lives below.

The event name is `kind`. JSON data is a positioned `HubStreamEvent` containing the event envelope (`kind`, `createdAtMs`, `payload`) plus `eventSeq` and `epochId`. Store mutations return invalidations to the caller for publication after commit, and the same broadcaster also emits the six high-signal best-effort notifications defined in [Unified Notifications](mcp-events.md#shared-notification-catalog) for Web UI alerts, CLI Watch, and live MCP streams. An unsuccessful transaction publishes nothing. The Hub retains the latest 2,000 outbound events in a bounded in-memory replay ring and broadcasts live events through a bounded 128-signal per-subscriber backlog; there is no durable log or delivery guarantee, and callers always read authoritative routes before acting.

The Hub assigns each outbound event a monotonic `eventSeq` starting at 1 within its process epoch and an opaque `epochId` that changes whenever the Hub restarts. `GET /v1/events` accepts optional query parameters `after_event=<seq>` and `epoch=<id>`; every other parameter and `Last-Event-ID` are rejected with `400 InvalidInput`. With `after_event`, if `epoch` is present and differs from the current `epochId`, or if `after_event` lies outside the retained ring (including a future sequence), the stream emits one `resyncRequired` event carrying the current `eventSeq` and `epochId` and then continues live, so the client performs full authoritative reads to reconcile. Otherwise the stream first replays retained events with `eventSeq > after_event` in ascending order, then seamlessly continues with live events; it never repeats an event at or below the resumed cursor. Without `after_event`, the stream starts at live events only. A lagging live subscriber without a resumed cursor disconnects and recovers via HTTP; a resumed subscriber recovers missing retained events from the ring or receives `resyncRequired` when they were evicted.

The `resyncRequired` event has kind `resyncRequired`, the current latest `eventSeq` (or 0 before the epoch's first event), the current `epochId`, and a payload identifying the reason (`epochMismatch`, `evicted`, or `afterEventAhead`), the requested cursor/epoch when applicable, `currentEventSeq`, and the earliest retained sequence when the ring is nonempty. A client may resume again from that event's `eventSeq`/`epochId` after reconciling. Stream authorization is revalidated before emitting any authority-affecting event, including a replayed one, and on the 60-second tick; a failed check ends the stream. See [stream authorization](authorization.md#principals-and-permission-tiers).

The [Store kind list](../../crates/store/src/events.rs) identifies the wire kinds. `task.*` refreshes the named Task, relevant lists, relationships and ancestors. `task.lifecycle` invalidates Task status, connectivity/control freshness, round history and derived aggregates after a lifecycle or settlement change; clients reread the authoritative routes. `worker.*` refreshes the fleet and the named Worker. Metric and Activity changes refresh the respective visible series. Catalog, settings and credential signals invalidate their own resources.

## Ingress Bounds and Shutdown

- Authenticated routes verify the bearer token or browser session cookie **before** reading/parsing request bodies (`401` on invalid credentials). `POST /v1/auth/web/login` is the sole bounded-body exception because the submitted Web login credential is the secret being verified; it requires same-origin `Origin`, enforces the 8 KiB form limit, reads that body outside the global command pool before acquiring a quarter of the command budget, keeps those permits with the blocking derivation, and never logs the body. `POST /v1/worker/pair` receives no credential and likewise buffers and validates its bounded unauthenticated body before taking a command permit, holding a permit only around the redemption write. There is no Device polling route.
- Command requests enforce the fixed [ingress bounds](storage.md#fixed-constants) for body size, request timeout, and concurrency. Raw archive and Artifact transfers share one pool. Uploads hold their permits through staging, verification, and publication. The download timeout covers preparation, and the streamed response retains its permit through delivery. Live Task control, detached Space Chat and Inbox relays, and explicit webhook tests hold command capacity through completion. `/v1/events` and `GET /mcp` share the stream pool with WSS and MCP watches. SSE acquires before subscribing or resolving replay and holds the permit until disconnect or shutdown. HTTP admission overflow returns `503`. `/v1/health`, SSE, and WSS are excluded from request timeout and command concurrency permits.
- On `SIGTERM` / `SIGINT`, Hub stops admitting new mutations, drains in-flight requests up to `shutdownTimeoutMs` in `hub.yaml` (default 30 s per [Overridable defaults](storage.md#overridable-defaults)), and closes connections. The deadline covers the HTTP server, including streams. The process can exit while synchronous work is still running. A timeout proves neither rollback nor completion.
