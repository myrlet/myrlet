# Hub API

Hub exposes authenticated HTTP commands/queries and an SSE event stream over HTTPS (or loopback HTTP for local development). Workers connect over WSS for wakeup hints and control frames, and call dedicated Hub HTTP endpoints for claims, Progress, Result, Finish, Activity, and Deliverable reporting.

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

A `400 InvalidInput` names the offending `param` or `field` where the Hub can identify it (malformed path identifiers, out-of-range query bounds, duplicate or unknown query parameters); a `400 BadRequest` covers a structurally invalid JSON body and reports the serde message (bounded) so the client can see which field or type was wrong. A malformed identifier in the path is `400 InvalidInput`; a syntactically valid identifier that is simply outside the caller's visibility boundary still follows its route's concealment rule (`404 NotFound`). Query bounds such as `limit` and `maxDepth` are rejected when out of range and never silently clamped.

`401 Unauthorized` means the credential is missing, unknown, revoked, or otherwise invalid; it never names a tier. For bearer-authenticated CLI and Worker requests, it distinguishes a missing `Authorization` header, a header that is not `Bearer <token>`, and an unknown token in its `message`. Browser requests authenticate with the Web Admin cookie and receive `401` when that cookie is missing, invalid, or revoked. `403 Forbidden` means the credential authenticated but its authority is insufficient. A tier denial carries `requiredTier` / `currentTier`; an owner-tier Worker without authority on the Task receives `403 NotTaskOwner` with no tier fields. `404 NotFound` may conceal a Task outside a Worker's visibility boundary. A `405 MethodNotAllowed` carries an `Allow` header listing the methods the matched route accepts.

Space catalog failures use `409 SpaceExists`, `409 SpaceProtected`, and `409 SpaceInUse`, or `400 InvalidInput` for invalid fields. A Task referencing an unknown `spaceId` is `400 InvalidInput`. A first claim whose Context snapshot exceeds the fixed budget leaves the Task `queued` and returns `409 ContextSnapshotTooLarge`, naming the measured size and limit in its message. Deliverable and Artifact validation, size, offset, and integrity errors are defined in [Deliverable Artifact and Link reporting](#deliverable-artifact-and-link-reporting).

Capability management returns `409 CapabilityExists` when the name is already listed and `409 CapabilityInUse` when a non-terminal Task still requires it. An `Idempotency-Key` is scoped to the effective caller (the Admin principal, or the Worker's `workerId`) and the operation: repeating the same key with the same request body replays the stored response, while reusing it with a different body returns `409 IdempotencyConflict`. Transport and server failures use `413 PayloadTooLarge` for a body above the configured ingress bound, `408 RequestTimeout` when a request exceeds the configured timeout, `503 ServiceUnavailable` while the Hub is not accepting new commands, and `500 InternalError` with a `requestId` correlating the Hub log; no internal SQLite, I/O, or filesystem cause is echoed.

## Authorization on the Wire

The Hub authenticates either the Admin principal or a Worker principal. A Worker principal has a server-controlled `permissionTier` of `worker` or `owner`; both tiers use the same Worker credential and `workerId`.

- **Worker-tier credential:** Worker-bound claim/report operations; full read of Tasks claimed by that Worker; one-hop limited summaries of directly related Tasks.
- **Owner-tier Worker credential:** all Worker operations plus global Task reads, Task coordination writes under the Task ownership rules, and read-only Worker operational and reported Task runtime observability.
- **Admin credential:** a per-device CLI bearer credential or the single Web Admin cookie; either authorizes global reads, all Task coordination writes, and Worker/system administration. Admin cannot impersonate a Worker for WSS, claims, Progress, Result, Finish, Activity, or cancellation acknowledgements. Hub Local Root is not an HTTP credential and is not accepted by any route.

Worker read authorization is established by the Task's claim (`claimedWorkerId`), not by `preferredWorkerId`. A related-Task read is limited to the direct parent, direct children, direct dependencies, and direct dependents of the claimed Task, and returns only the limited summary defined in [Authorization — Task read visibility](authorization.md#task-read-visibility). It does not recursively expand visibility.

Task writes require **authority on the Task**: a Worker may manage a Task only if it is the effective owner of that Task or of an ancestor (see [Authorization — Task ownership](authorization.md#task-ownership)). The Worker executing a Task gains no authority from its claim.

Global reads and streams are Owner/Admin-only. Worker-tier credentials cannot enumerate all Tasks, events, or Workers. Worker reads of `GET /v1/tasks/{id}`, `/tree`, and `/eligibility` are authorized against the Worker's claimed Task and the direct related-Task boundary. A valid credential that lacks the required tier receives `403 Forbidden`; a Worker without Task authority receives `403 NotTaskOwner`. A Task outside the Worker's visibility boundary may return `404 NotFound` to avoid disclosing its existence. For Worker submission or bundle import under a missing parent, the authority check returns `403 NotTaskOwner` before revealing existence. Invalid or missing credentials return `401 Unauthorized`.

Admin CLI bearer credentials and the Web Admin cookie authenticate the same distinct Admin principal. The Admin CLI verifier is checked before the Worker verifier, so an Admin token collision can never authenticate as a Worker. Admin CLI bearers are never accepted on Worker-only paths (WSS, claims, Progress, Result, Finish, Activity, Deliverable writes). The Web Admin cookie is accepted only for same-origin browser requests. Hub Local Root is available only through the local operating-system control path and is never accepted over HTTP. The full tier and credential lifecycle rules live in [Authorization — Principals and permission tiers](authorization.md#principals-and-permission-tiers) and [Authorization — Admin credential lifecycle](authorization.md#admin-credential-lifecycle).

### Task read responses

`GET /v1/tasks/{id}` returns `TaskReadResponse`, an untagged union with two mutually exclusive variants:

```json
// Full: Owner, Admin, and the claiming Worker
{ "task": { ... }, "related": [ ... ], "relatedTruncated": false }

// Related: a Worker reading a directly related Task
{ "summary": { ... } }
```

- The full variant carries the complete `task` record and the bounded `related` list; it has **no** `summary` key.
- The related variant carries **only** `summary`, with no `task`, `related`, or `relatedTruncated`.
- The presence of `task` versus `summary` is the discriminant; a client must not read `summary` on a full read or `task` on a related read.
- `related` carries one-hop relatives as limited summaries (identifiers, `parentTaskId`, `depth`, `title`, `status`, `dependencies`, `blockedBy`) — never the prompt, input, expected output, external references, metadata, claim, Progress, Deliverable, run record, or Activity.
- `related` is bounded to `200` entries ordered by `(createdAtMs, id)`, read through the parent and reverse-dependency indexes. When a Task has more direct relatives than that page, `relatedTruncated` is `true`; the response is never silently short.
- Owner/Admin global Task reads return `related: []` and `relatedTruncated: false`; global readers already enumerate every Task, so the Hub does not run a second relation query. The bounded relation page is populated only for the claiming Worker.
- Visibility anchors on the Task's claim and never expands recursively from a related Task.

The authorized full Task detail returns `task.progress` as the ordered [step array](harness-integration.md#progress-steps), with `null` before any accepted report and `[]` for an explicitly empty plan. Limited one-hop reads omit both Progress projections.

Task list and global snapshot entries expose only `progressSummary`, derived from the same latest accepted report. For the three-step example in [Harness integration](harness-integration.md#progress-steps), the summary is:

```json
{"resolvedSteps": 1, "totalSteps": 3, "percentage": 33}
```

`totalSteps` counts every step. `resolvedSteps` counts both `done` and `skipped`. `percentage` is the integer floor of `100 × resolvedSteps / totalSteps`. For example, one done step and one skipped step out of two yield 100%. Full detail preserves the two distinct statuses for display. Before the first report, `progressSummary` is `null`. For an accepted empty plan both counts are zero and `percentage` is `null`. Progress carries no whole-Task estimate; consumers never predict remaining time, subtract elapsed time, or derive a whole-Task estimate from step counts, `estimateMin`, prior durations, or step timestamps.

The full Task record adds the run record (`executorKind`, `model`, `sessionId`, `startedAtMs`, `endedAtMs`, `endOutcome`, `usage`), `activityCount`, the one `deliverable` object, and the lifecycle stamps `terminalAtMs` and `archivedAtMs` (see [Task model — Archival](task-model.md#archival)). `endOutcome` is `completed`, `failed`, or `interrupted` when the Worker observed a conclusive final native turn ending, and absent otherwise (unknown); it is not a Task success verdict. It never carries Activity item bodies; read those through `GET /v1/tasks/{id}/activity`. The Deliverable shape is owned by [Deliverables](deliverables.md); Activity and run-record semantics are owned by [Harness integration — Run record and execution outcome](harness-integration.md#run-record-and-execution-outcome).

`GET /v1/tasks/{id}/tree` uses the same `related` / `relatedTruncated` page for a Worker anchor. Owner/Admin reads leave `related` empty because their global reads already expose every Task.

Every HTTP, SSE, WSS, Snapshot, and resource path enforces authorization at the Hub. Client-side filtering is not an authorization boundary.

### Task list filters and pagination

`GET /v1/tasks` accepts optional filters and keyset pagination and keeps its bounded newest-first default:

- Filters: `status` (one of the six Task states), `parentTaskId`, `spaceId`, `claimedWorkerId`, `ownerWorkerId`, and `archived`. Filters combine with `AND`; an absent filter is not applied. `spaceId` is an exact match against the Task's referenced [Space](spaces.md). `archived` is `include` (default; no archive predicate), `exclude` (`archived_at_ms IS NULL`), or `only` (`archived_at_ms IS NOT NULL`). A `status=draft` filter selects drafts explicitly; an unfiltered list and the Snapshot also include them. Only the Active/queued backlog, wakeup, and claim candidates exclude drafts, and no queued count includes them.
- Pagination: `limit` (`1..=2000`, default `500`) and `cursor`. A `limit` outside the range is `400 InvalidInput` naming `limit`; it is never clamped. The cursor is the opaque `nextCursor` a previous response returned. The page is ordered by `(createdAtMs DESC, id DESC)`; the cursor encodes the last returned `(createdAtMs, id)`, so a page continues strictly after it without offset drift as new Tasks arrive.
- Every page reports `totalTasks` (the total matching the filters, not the page), `truncated` (whether more matches remain), `nextCursor` (`null` on the last page), and `eventCursor`. A Task summary shape is unchanged from the Snapshot summary.
- An unknown or repeated Task list query parameter, unknown `status` or `archived` value, or malformed `cursor` is a `400`; filtering never bypasses authorization (the route stays Owner/Admin).

### Eligibility diagnostics

`GET /v1/tasks/{id}/eligibility` returns the base `TaskEligibility` (`taskId`, `claimable`, `blockedBy`) plus a `diagnostics` object with read-only hints that explain why a `queued` Task is not being claimed. These are advisory observations over the current Hub state, never a reservation or a scheduling decision:

- A `draft` is never claimable (`claimable: false`) regardless of Worker availability, dependencies, or elapsed time; its diagnostics describe capability fit but cannot release it.

- `onlineEligibleWorkerCount`: online, approved, unrevoked Workers that satisfy the configured eligibility predicate — configured `slots > 0` and every `requiredCapabilities` entry reported. This is configured Slot capacity, not live free capacity: which Slots are busy is Worker-local, and the Hub never reserves one. It means a single Worker that could run the Task when a Slot is available, not one with a currently idle Slot.
- `missingCapabilities`: `requiredCapabilities` names that no **online** Worker (approved, unrevoked — not only fully eligible ones) reports. Capability coverage is judged across all online Workers, so two Workers that each cover one required capability report no missing name even when no single Worker covers both.
- `workerWithPreferredRoleOnline` / `workerWithPreferredExecutorKindOnline`: whether any online Worker matches the Task's soft `preferredRole` / `preferredExecutorKind` (`null` when the Task sets no such preference).
- `queuedForMs`: elapsed time since the Task was created (`now - createdAtMs`); `null` unless it is `queued`. The Hub stores no separate queue-entry timestamp, so any time the Task spent `held` before it became `queued` is included.
- A pending approval gate can leave `onlineEligibleWorkerCount` at `0` while Workers are online; the field therefore reflects approval and capability fit, not raw connectivity.

## Endpoint Surface

### Public & Health

| Method & Path | Purpose |
| --- | --- |
| `GET /health` | Process liveness probe (unauthenticated, unbounded). |
| `GET /v1/health` | Unauthenticated Hub identity/liveness response `{ status, hubId }`. `hubId` is the stable Hub installation ID from `hub_settings`; Admin CLI credential binding checks this endpoint before sending a stored Admin token. |
| `POST /v1/pair` | Redeem a one-time pairing code (`{ enrollmentCode, workerId }`) for `{ hubId, workerId, credential }` in one step (body/timeout/concurrency bounded). |

### Embedded Web UI (Admin-only)

`hub` embeds the built React/TypeScript/Vite Client (`apps/web`) in its binary and serves it from the Hub origin, so the browser talks to the same origin as the API (zero CORS).

- The embedded Web UI requires the Hub's shared Web login credential at a native login form and then uses the separate opaque browser session carried in a same-origin HttpOnly cookie; it does not expose Worker-tier or Owner-tier access. A future Desktop shell must use an explicitly defined secure authentication transport; it does not inherit the browser-cookie contract by assumption. Programmatic HTTP clients use an Admin CLI bearer credential or a `worker` / `owner` credential; the Hub enforces authorization per route.
- `GET`/`HEAD` on any path outside `/v1/*` and `/health` serves a static asset; unknown non-asset paths fall back to `index.html` for client-side (SPA) routing.
- Enabled by default (`uiEnabled: true`); set `uiEnabled: false` in `hub/hub.yaml` to disable it, after which UI paths return the JSON `404 NotFound` error body.
- `/v1/*` NEVER falls back to HTML: an unknown `/v1/*` path always returns the JSON `404 NotFound` error body, whether or not the UI is enabled.
- Every UI response carries strict security headers: `Content-Security-Policy` (self-only scripts and connections, `frame-ancestors 'none'`), `X-Content-Type-Options: nosniff`, `Referrer-Policy: same-origin`, and `X-Frame-Options: DENY`. `same-origin` withholds the referrer from every cross-origin request; `no-referrer` cannot be used because Chromium sends `Origin: null` on the native login form POST, which the Hub's same-origin check rejects.
- The shared Web login credential (a random Web Admin Token or an operator-chosen passphrase) is submitted only through the native same-origin login form. A successful login issues a separate opaque random browser session, carried in a persistent HttpOnly cookie; the credential itself is never in the cookie. The form is not intercepted by application JavaScript; no credential or session is copied into JS state, `localStorage`, `sessionStorage`, URLs, or packaged Web assets. The cookie and CSRF rules are owned by [Authorization — Principal and permission tiers](authorization.md#principals-and-permission-tiers); rotating the shared credential deletes every browser session.

### Authentication and Admin Credential Lifecycle

| Method & Path | Authorization and contract |
| --- | --- |
| `POST /v1/auth/device-requests` | Public Device Authorization start; no request body. Returns `201 { requestId, deviceCode, userCode, verificationUrl, expiresAtMs, pollIntervalSeconds }`. `deviceCode` is a high-entropy secret held only in CLI process memory; `userCode` and `requestId` are short-lived approval identifiers. Creation uses the [fixed Device Authorization lifetime, polling interval, and Hub-wide creation rate](storage.md#fixed-constants); over-limit creation returns `429 DeviceAuthorizationRateLimited`. |
| `POST /v1/auth/device-token` | Device Authorization poll/redeem; no request body, requires `Authorization: Device <deviceCode>`. Returns `202 { status: "pending", pollIntervalSeconds }` while awaiting approval, or `200 { status: "approved", hubId, credentialId, credential }` exactly once after approval. While the request row is retained, denied or consumed requests return `403 DeviceAuthorizationDenied` or `410 DeviceAuthorizationConsumed` respectively, even after expiry; an expired pending or approved request returns `410 DeviceAuthorizationExpired`. Unknown codes, including codes whose rows have been swept, return `401 Unauthorized`. The CLI stops on a terminal response and respects the returned polling interval. The device code is never logged and is not accepted on any other route. |
| `POST /v1/auth/web/login` | Public same-origin login using `Content-Type: application/x-www-form-urlencoded` with one `password` field carrying the shared Web login credential (random Web Admin Token or chosen passphrase). This native-form endpoint is the sole exception to authentication-before-body-parsing: it enforces the global request-body bound (8 KiB for the form) and same-origin `Origin` check, reads and verifies the credential, then returns `303 See Other` to `/` with the `myrlet_admin` cookie set to a **new opaque browser session**, never to the submitted credential. Passphrase verification is salted, costed, and bounded to four concurrent derivations; the bounded form is read before a derivation slot is taken. The request body is never logged. An invalid or absent credential returns `303 See Other` to the fixed `/?sign-in=failed` marker with no cookie, so the browser stays on the login form and the generic message never includes the submitted credential. |
| `POST /v1/auth/web/logout` | Public same-origin logout; no body required. Enforces the same same-origin `Origin` check as login (a missing or mismatched `Origin` is refused). Ends the presented browser session server-side and clears this browser's `myrlet_admin` cookie with an expired value, returning `204`; it does not rotate or revoke the shared Web login credential. |
| `GET /v1/admin/device-requests` | Admin CLI bearer or Web Admin cookie. Lists pending requests as `{ requests: [{ requestId, userCode, createdAtMs, expiresAtMs }] }`; never returns device codes. |
| `POST /v1/admin/device-requests/{requestId}/approve` | Admin CLI bearer or Web Admin cookie. Approves one pending request and returns `204`. Local Root uses the local socket, not this HTTP route. |
| `POST /v1/admin/device-requests/{requestId}/deny` | Admin CLI bearer or Web Admin cookie. Denies one pending request and returns `204`. |
| `GET /v1/admin/credentials` | Admin CLI bearer or Web Admin cookie. Lists `{ credentials: [{ credentialId, createdAtMs }] }`; never returns token material. |
| `DELETE /v1/admin/credentials/{credentialId}` | Admin CLI bearer or Web Admin cookie. Revokes another CLI credential and returns `204`; attempting to revoke the credential authenticating the request returns `403 CannotRevokeOwnCredential`. |
| `POST /v1/admin/web-token/rotate` | Admin CLI bearer only; Web browser session is not accepted for this route so the shared credential is never returned to frontend JavaScript. Replaces the shared credential with a fresh random Web Admin Token, deletes every browser session, and returns `{ webAdminToken }` once; the CLI displays it once to the terminal and never persists or logs it. Returns `409 WebAdminTokenNotProvisioned` if no shared credential exists; Local Root creates the initial credential (token or passphrase) and may create or rotate either mode through the local socket. |

Local Root has no HTTP route. `myrlet --local ...` connects to `$MYRLET_HOME/hub/admin.sock`; it is never translated into a bearer request. The local-only command surface and peer-credential checks are defined in [Authorization — Hub Local Root](authorization.md#hub-local-root).

### Reads (Owner/Admin global; Worker-scoped Task detail)

| Method & Path | Authorization and purpose |
| --- | --- |
| `GET /v1/snapshot` | Owner/Admin. Primary global read view: cluster/Worker inventory, bounded Task summaries, current claims & Progress summaries, and current `eventCursor`. |
| `GET /v1/tasks` | Owner/Admin. Bounded global Task summaries, newest-first by default, with optional `status`, `parentTaskId`, `spaceId`, `claimedWorkerId`, `ownerWorkerId`, and `archived` filters and keyset pagination by `(?cursor=, ?limit=)`; returns `totalTasks`, `truncated`, `nextCursor`, and `eventCursor`. See [Task list filters and pagination](#task-list-filters-and-pagination). |
| `GET /v1/tasks/{id}` | Owner/Admin may read any Task in full. Worker may read its claimed Task in full, or a directly related Task as a limited summary. |
| `GET /v1/tasks/{id}/tree` | Owner/Admin may read the bounded tree. Worker access is anchored to its claimed Task and returns only the anchor Task plus the fixed one-hop related-Task page. Optional `?direction=ancestors\|descendants` (default `descendants`), `?maxDepth=<1..5>` (default `5`), and `?limit=<1..500>` (default `200`) bound the global walk; an unknown or repeated parameter, an unknown direction, or an out-of-range `maxDepth` / `limit` is `400 InvalidInput` (never clamped), and `truncated` reports whether the bound clipped the tree. A Worker-scoped read rejects `direction`, `maxDepth`, and `limit` with `400 InvalidInput` because its response is always the fixed anchor page. |
| `GET /v1/tasks/{id}/eligibility` | Owner/Admin may inspect any Task. Worker may inspect only its claimed Task or a directly related Task. Returns read-only claimability diagnostics: `claimable`, `blockedBy`, and the `diagnostics` hints below. |
| `GET /v1/tasks/{id}/activity?after=<seq>&limit=<n>` | Owner/Admin for any Task; the claiming Worker for its own Task. Paginated Activity timeline ordered by `seq`. `after` and `limit` are the only accepted query parameters; an unknown or repeated parameter or an out-of-range `limit` (`1..=1000`, default `200`) is `400 InvalidInput`. |
| `GET /v1/tasks/{id}/archive` | Owner/Admin for any Task; the claiming Worker for its own Task. The exact uncompressed Harness stdout bytes; `404` when absent or unconfirmed. Never included in summaries or related reads. |
| `GET /v1/tasks/{taskId}/deliverable/artifacts/{artifactId}` | Owner/Admin for any Task; the claiming Worker for its own Task. Downloads one confirmed Artifact as an attachment. |
| `GET /v1/events` | Owner/Admin. Resumable global SSE invalidation stream (`Last-Event-ID` or `?cursor=<seq>`; `Last-Event-ID` wins when both are present). `cursor` is the only accepted query parameter; an unknown or repeated parameter is `400 InvalidInput`. Worker-tier credentials do not receive the global event stream. A Worker stream is revalidated against its original credential before it emits: once before replay, on each trust signal for its Worker, and on a 60-second safety tick that runs throughout the stream — replay included. An Admin stream validates its original Admin CLI credential or browser session before replay, subscribes to Admin credential-change events, and revalidates on a matching event before emitting another frame. Logging out one browser session closes only the streams authenticated by that session; revoking a CLI credential closes only streams authenticated by that credential; rotating or clearing the shared Web login credential deletes every browser session, so every Web-cookie stream fails revalidation and closes. Admin streams also revalidate on a 60-second safety tick; a lagged/lost invalidation subscription closes the stream fail-closed. Demotion, revocation, or rotation ends a stream without emitting a later protected event. Termination is not atomic: frames already written to the transport are delivered data, so the guarantee covers events not yet emitted. The revalidation rule is owned by [Authorization — Principals and permission tiers](authorization.md#principals-and-permission-tiers). |
| `GET /v1/workers` | Owner/Admin. The shared operational list view. Each entry is `SnapshotWorker`: connectivity and approval status, scheduling-relevant inventory (`slots`, `capabilities`, ordered `executors` with their advisory `models`), the derived `unknownCapabilities` list, the latest resource-metric sample with freshness, `permissionTier`, and the Worker `name` and `roles`. The list omits the three detail-only fields — `claimableTaskIds`, `createdAtMs`, and `rotatedAtMs` — which appear only on `GET /v1/workers/{id}`. For an Owner, `claimableTaskIds` is an empty list and both timestamps are absent; Admin additionally receives the credential lifecycle times. |
| `GET /v1/workers/{id}` | Owner/Admin. Returns `WorkerDetailView`: `worker` is the same `SnapshotWorker` entry as the list, including the latest resource-metric sample and freshness, and `claimableTaskIds` is always present — an empty `[]` for an Owner. Admin additionally receives the credential lifecycle times: `createdAtMs` is always present in the Admin view, while `rotatedAtMs` is omitted (not `null`) until a rotation timestamp exists, and `claimableTaskIds` carries the bounded list of that Worker's claimable Task IDs (empty when it may not claim). No separate Agent or Session runtime-state telemetry is defined by the current protocol; that is future work under #43. |
| `GET /v1/workers/{id}/metrics/history` | Owner/Admin. Bounded, paginated raw resource-metric history over a requested observation-time range, ordered by `sampleSeq`. Served entirely from Hub storage; the Hub never contacts the Worker. |
| `GET /v1/settings/security-trust` | Admin only. Read the Hub-wide trust policy `requireWorkerApproval`. Its semantics are owned by [Authorization — Worker trust and approval](authorization.md#worker-trust-and-approval). |
| `GET /v1/capabilities` | Any authenticated tier. Returns `[{ name, description }]`. See [Authorization — Capability list](authorization.md#capability-list). |
| `GET /v1/spaces` | Owner/Admin. The whole Space catalog, id-ordered. See [Spaces](spaces.md). |
| `GET /v1/spaces/{id}` | Owner/Admin. One Space. |
| `GET /v1/prompts` | Owner/Admin. Configured scoped Prompts as `{ id, name, byteLength, isDefault, createdAtMs, updatedAtMs }`, id-ordered. `isDefault` is derived from the shipped Hub template and the effective Hub text. See [Scoped Prompts and Context](context.md#management). |
| `GET /v1/prompts/{id}` | Owner/Admin. One Prompt including its `text` and derived `isDefault`; a `space:` or `worker:` scope whose Space or Worker does not exist, and an unconfigured Prompt, are `404 NotFound`. |
| `GET /v1/stats` | Owner/Admin. Lightweight read-only Hub operations overview: online/offline Worker counts, Task counts per status, and queued-wait counts. See [Hub operations statistics](#hub-operations-statistics). |

### Task Coordination (Owner-tier Worker credential or Admin, subject to Task ownership)

| Method & Path | Purpose |
| --- | --- |
| `POST /v1/tasks` | Submit one Task, authorizing execution (`Idempotency-Key` required). Returns `SubmitTaskResponse { task, eligible }`. Readiness rules are owned by [Task model — Submission and readiness](task-model.md#submission-and-readiness). |
| `POST /v1/tasks/drafts` | Create one Task as `draft` without authorizing execution (`Idempotency-Key` required). The body is a `TaskDefinition` in which `title` is required and `prompt` may be omitted or the empty string; every other bound still applies. Returns `201` with the created `TaskRecord`. See [Task model — Draft Capture, Trigger, and Repeat](task-model.md#draft-capture-trigger-and-repeat). |
| `POST /v1/tasks/{id}/trigger` | Manually release an existing `draft` Task under its existing ID (`Idempotency-Key` required). Validates the executable definition and applies the ordinary dependency-readiness rule. Returns `TriggerTaskResponse { taskId, status, nextDraftId }`; `nextDraftId` names the one successor draft created by a repeat draft and is `null` for an ordinary draft. A non-draft, terminal, or already released Task is `409 InvalidTransition`; an incomplete definition is `400 InvalidInput`. |
| `POST /v1/tasks/{id}` | Pending edit of any mutable `TaskDefinition` field or `dependencies` on an unclaimed Task (`Idempotency-Key` required); `parentTaskId`, `sourceTaskId`, and `clientRef` are immutable. See [Task model — Edits to an unclaimed Task](task-model.md#edits-to-an-unclaimed-task). |
| `POST /v1/tasks/{id}/cancel` | Cancel any non-terminal Task (`Idempotency-Key` required). The optional `reason` is at most 4 KiB; a longer value is `400 InvalidInput`. |
| `POST /v1/tasks/{id}/finish` | Explicitly finish a coordination-only Task that was never claimed (`Idempotency-Key` required). |
| `POST /v1/tasks/{id}/control` | Relay one live `append` request to the claiming Worker's live native execution. See [Live Task control](#live-task-control). |
| `POST /v1/tasks/{id}/owner` | Take ownership of a Task (`Idempotency-Key` required); emits `task.owner_changed`. See [Authorization — Task ownership](authorization.md#task-ownership). |
| `POST /v1/task-bundles/import` | Atomically submit up to 100 Tasks with local `clientRef` resolution (`Idempotency-Key`). See [Task model — Task Bundle Import](task-model.md#task-bundle-import). |

This tier exposes the Task coordination operations already defined by the [Task model](task-model.md). It does not introduce a separate dispatch or assignment API; Workers still claim queued Tasks, and `preferredWorkerId` remains a soft preference. Draft creation, editing, cancellation, and manual trigger use the same Task write authority and caller-scoped idempotency as the other coordination writes.

A manual trigger returns:

```json
{ "taskId": "task_…", "status": "queued", "nextDraftId": "task_…" }
```

`status` is `queued` when every declared dependency was already `finished`, otherwise `held`. `nextDraftId` is the one successor draft for a repeat draft and `null` otherwise.

### Admin Control Plane (`Authorization: Bearer <admin-token>`)

| Method & Path | Purpose |
| --- | --- |
| `POST /v1/enrollment-codes` | Issue a short-lived one-time Worker pairing code (`{ ttlSeconds, suggestedWorkerId? } -> { enrollmentCode, expiresAtMs, suggestedWorkerId? }`). The response echoes the optional `suggestedWorkerId` default from the request; it is `null` when none was supplied. |
| `POST /v1/workers/{id}/rotate` | Rotate a Worker's bearer credential (closes its active WSS session and preserves its permission tier). |
| `POST /v1/workers/{id}/revoke` | Revoke a Worker's credential and disconnect its active WSS session. |
| `PATCH /v1/workers/{id}` | Update any present `permissionTier` (`"worker" | "owner"`), display `name`, or `roles`, and return the stored values. Admin-only; the `admin` tier cannot be assigned to a Worker. Each change appends one `worker.updated { workerId, changedFields }` event. |
| `PATCH /v1/settings/security-trust` | Admin updates the `requireWorkerApproval` boolean and receives the stored value. |
| `POST /v1/workers/{id}/approve` | Approve a pending Worker. Repeating approval for an approved Worker succeeds. A revoked Worker requires a new Pair. |
| `POST /v1/capabilities` | Add a capability `{ name, description }`; a duplicate name returns `409`. Admin-only. See [Authorization — Capability list](authorization.md#capability-list). |
| `DELETE /v1/capabilities/{name}` | Remove a capability; returns `409` while any non-terminal Task's `requiredCapabilities` contains it. Admin-only. See [Authorization — Capability list](authorization.md#capability-list). |
| `POST /v1/spaces` | Create a Space `{ id, name }`; duplicate id returns `409 SpaceExists`. Admin-only. See [Spaces](spaces.md). |
| `PATCH /v1/spaces/{id}` | Update a present `name`. Admin-only. |
| `DELETE /v1/spaces/{id}` | Delete an unreferenced Space and its Space Prompt. `general` returns `409 SpaceProtected`; any referenced Space returns `409 SpaceInUse`. Admin-only. |
| `PUT /v1/prompts/{id}` | Create or replace the scope's one Prompt with `{ text }`. Admin-only. See [Scoped Prompts and Context](context.md#management). |
| `DELETE /v1/prompts/{id}` | Delete the scope's Prompt; an unconfigured Prompt is `404`. Admin-only. |

### Worker Control & Reporting (Worker credential: `worker` or `owner` tier)

| Method & Path | Purpose |
| --- | --- |
| `GET /v1/workers/connect` | Authenticated Worker WSS upgrade endpoint. |
| `POST /v1/workers/claim` | Explicitly claim one `queued` Task for one Slot. |
| `POST /v1/worker/metrics` | Append a bounded batch of Worker resource-metric samples for the authenticated Worker. |
| `POST /v1/worker/tasks/{taskId}/progress` | Report latest Harness-authored Progress for a Task claimed by this Worker. |
| `POST /v1/worker/tasks/{taskId}/result` | Reconcile the Task's latest Markdown Result, or clear it, for a Task claimed by this Worker. |
| `GET /v1/worker/tasks/{taskId}/result` | Read the current Hub Result copy for this Worker's own Task (`myrlet result <task-id> --status` comparison; no write). |
| `POST /v1/worker/tasks/{taskId}/finish` | Report Worker end of handling for a Task claimed by this Worker. |
| `POST /v1/worker/tasks/{taskId}/activity` | Upload Harness Activity items, the optional run record, and the optional Summary for a Task claimed by this Worker. |
| `POST /v1/worker/tasks/{taskId}/archive/chunks` | Append one bounded chunk of the compressed Harness stdout archive. |
| `POST /v1/worker/tasks/{taskId}/archive/finalize` | Verify the declared uncompressed length and SHA-256 and confirm the one archive. |
| `PUT /v1/worker/tasks/{taskId}/deliverable/artifacts/{artifactId}` | Register Artifact metadata and begin or resume an upload. |
| `POST /v1/worker/tasks/{taskId}/deliverable/artifacts/{artifactId}/chunks` | Append one bounded Artifact byte chunk. |
| `POST /v1/worker/tasks/{taskId}/deliverable/artifacts/{artifactId}/finalize` | Verify Artifact length and SHA-256 and publish it. |
| `DELETE /v1/worker/tasks/{taskId}/deliverable/artifacts/{artifactId}` | Remove a pending or confirmed Artifact. |
| `PUT /v1/worker/tasks/{taskId}/deliverable/links/{linkId}` | Register the identified Link metadata. |
| `DELETE /v1/worker/tasks/{taskId}/deliverable/links/{linkId}` | Remove a Link. |

The Admin principal is not accepted on Worker Control & Reporting routes.

## Live Task control

`POST /v1/tasks/{id}/control` (Task write authority, as for cancel; no `Idempotency-Key` — `requestId` is the end-to-end idempotency key). Append is the only live operation:

```json
{ "requestId": "req_7f3c", "operation": "append", "message": "Also update the changelog.", "delivery": "followUp" }
```

- `operation` is `"append"`. `message` is required, nonblank, and at most 64 KiB. `delivery` is optional (`"steer"` or `"followUp"`, default `"followUp"`). An undecodable body, an invalid `requestId`, or a blank/oversized `message` is `400` (`InvalidInput` for a shape the DTO accepts but validation rejects).
- Returns `200 TaskControlReply`:

```json
{ "taskId": "task_…", "requestId": "req_7f3c", "operation": "append", "outcome": "accepted", "delivery": "followUp", "reason": "heldByWorker" }
```

- A Task that is not `dispatched` answers `rejected` (`taskNotDispatched`); a `process` Executor answers `unsupported` (`notInteractive`); an offline claiming Worker answers `unavailable` (`workerOffline`); no Worker answer within the fixed control reply timeout answers `uncertain` (`replyTimeout`). The full outcome vocabulary is owned by [Worker protocol — Live Harness Control](worker-protocol.md#live-harness-control).
- There is no `GET` status read and no pause/resume operation. Nothing is persisted: no event, Snapshot field, Task column, or idempotency record is written for an append request. Appended messages appear in the Task's Activity timeline once emitted by the Harness. The operation acts only on the same live Task execution; it never restores or reuses another Task's native Session.

## Claiming a Task

`POST /v1/workers/claim`

```json
{ "taskId": "task_…", "slotId": "slot-1", "executorKind": null }
```

- The Worker credential identifies the claimant, and the request must carry the current connection token (`Myrlet-Connection-Id`); a missing or superseded token returns `409 StaleWrite`. See [Worker protocol — Current Connection](worker-protocol.md#current-connection).
- The Hub also requires Worker approval. In the same transaction it rechecks: Task `queued` with every dependency `finished`, no existing claim for the Task, `slotId` within `slot-1`…`slot-N` (from the latest reported inventory), every `requiredCapabilities` entry present in the Worker's reported capabilities, and any requested `executorKind` configured on the Worker (from the latest reported inventory).
- If `executorKind` is omitted the Hub resolves the Task's `preferredExecutorKind` when configured, else the Worker's first configured kind; a preference never blocks a claim.
- The claim is committed by writing the claim fields onto the Task and moving it to `dispatched`. The single-writer transaction lets one racing claim win. A losing claimant receives `409 InvalidTransition` / `409 AlreadyClaimed`.
- Replaying the claim for a Task still `dispatched` and claimed by the same Worker and Slot returns the existing Task. Terminal Tasks return `409 AlreadyClaimed`. A different Worker or Slot cannot recover that claim.
- Returns `ClaimTaskResponse { task, context }`. The **first committed claim** reads the Hub Prompt, the Task's Space Prompt, and the claiming Worker's Prompt and captures them on the Task row in the claim transaction as one snapshot (`spaceId`, `workerId`, and the three optional texts). The fixed 192 KiB serialized `TaskDefinition` + snapshot budget is checked before the claim commits; a larger Context leaves the Task `queued` and returns `409 ContextSnapshotTooLarge`. A replayed claim returns the stored snapshot byte for byte even if a Prompt has since changed. It is delivered only here, to the claiming Worker; the captured snapshot never appears on Task reads, Task lists, the Snapshot, Worker inventory, or SSE payloads. See [Scoped Prompts and Context](context.md#claim-snapshot).

## Worker Progress, Result, Finish, Activity, Deliverable, and Archive Reporting (HTTP)

Progress, Result, Finish, Activity, Deliverable writes, and the raw archive are **HTTP-only** (not WSS frames). All Worker writes require the Worker's bearer token matching the Task's `claimedWorkerId` plus the current `Myrlet-Connection-Id` token; a different or revoked credential returns `401` / `403`, and a superseded connection token returns `409 StaleWrite` (see [Worker protocol — Current Connection](worker-protocol.md#current-connection)). An older Progress or Result observation stamp returns `409 StaleObservation`; it does not invalidate the current connection. The Hub keeps **one latest value per Task** for Progress and Result, one row per `(taskId, seq)` for Activity, and bounded Artifact/Link metadata as defined by [Storage](storage.md#fixed-constants). There is no revision history or revision counter. The convergence rules are owned by [Harness integration — Result, Progress, and activity convergence](harness-integration.md#result-progress-and-activity-convergence).

### `POST /v1/worker/tasks/{taskId}/progress`

```json
{ "observedAtMs": 1764070000123, "progress": [{ "index": 1, "title": "Run tests", "status": "running", "estimateMin": 5 }] }
```

- The Worker forwards the [validated report](harness-integration.md#progress-steps) and adds `observedAtMs` for write ordering. The Hub checks the HTTP body limit, envelope shape and wire types, authenticated claim ownership, current connection and observation stamp. Full step validation runs once at the Worker boundary.
- Hub stores **one latest-value row per Task**.
- The observation stamp alone decides order: equal `observedAtMs` is an idempotent duplicate, an older one is rejected so retries cannot move Progress backwards, and every newer one is stored — even if its content is unchanged — so the stored watermark always advances. Suppressing unchanged content is the Worker's job; the Hub never compares report bodies.
- Returns `ProgressReceipt { taskId, acceptedAtMs, firstAcceptedAtMs, duplicate }`.
- The first accepted report sets immutable `firstAcceptedAtMs` on the receipt. Even an all-pending snapshot proves only that the Harness has reported.
- Progress never changes Task status and remains accepted even after cancellation.

### `POST /v1/worker/tasks/{taskId}/finish`

```json
{}
```

- Outcome-free: carries no success/failure flag, exit code, summary, or artifact.
- Returns `FinishReceipt { taskId, taskStatus, changed }`.
- Idempotent on replay (`changed: false`).
- If the Task is already `cancelled`, Hub returns `cancelled` unchanged and never reverts it.
- Otherwise Hub moves the Task to `finished` and releases any waiting siblings that become ready.

### `POST /v1/worker/tasks/{taskId}/result`

```json
{ "observedAtMs": 1764070000456, "text": "# Findings\n\n- one" }
```

- `text` is required and must be present. `Some(bounded Markdown)` (max 64 KiB per [Storage and configuration](storage.md#fixed-constants), non-blank) sets the value; explicit `null` states that a completed local recovery found **no Result** and clears any stored copy. An omitted `text` is `400 InvalidInput` and leaves the stored Result unchanged, so a truncated or malformed report can never clear it.
- Result writes carry `observedAtMs` like Progress; the Hub rejects a value older than the stored one, so a delayed write can never undo a newer value. The Worker keeps the stamp monotonic and persisted.
- The Hub keeps the latest value plus the SHA-256 of its exact text. An identical digest is a no-op (`duplicate: true`). Different content **replaces** the value — there is no write-once rule and no history.
- Accepted for a claimed, `finished`, or `cancelled` Task. A `null` clear is only legitimate after the Worker has completed local recovery and confirmed absence or emptiness; an unreadable, unsafe, or partially written file must never be treated as absence. File classification is owned by [Harness integration — Progress and Result files](harness-integration.md#progress-and-result-files).
- Returns `ResultReceipt { taskId, recordedAtMs, resultSha256, cleared, duplicate }` and emits one `task.deliverable` invalidation event when it changes anything.
- A Result never changes Task status and is not a verdict. Hub stores it as `deliverable.result`; `GET /v1/tasks/{id}` exposes the nested Result in the Task's one Deliverable. Deliverable contents are **not** part of the Snapshot.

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
    "endedAtMs": 1764070060000,
    "usage": { "inputTokens": 1200, "outputTokens": 340, "cacheReadTokens": 0, "cacheWriteTokens": 0, "reasoningTokens": null }
  },
  "items": [
    { "seq": 0, "kind": "message", "data": { "role": "assistant", "status": "completed", "text": "I will update the config." } },
    { "seq": 1, "kind": "fileChange", "data": { "status": "completed", "files": [
      { "path": "src/config.rs", "action": "modify", "addedLines": 12, "deletedLines": 3 },
      { "path": "src/main.rs", "action": "modify", "addedLines": null, "deletedLines": null }
    ] } }
  ],
  "summary": "Optional latest Summary text"
}
```

- **Upsert by `(taskId, seq)`**: store the complete latest [Activity item](#activity-item) at its sequence number. Worker projection and restart semantics belong to [Activity capture](harness-integration.md#activity-capture).
- **`run` is merged field by field** as it becomes known. `model` and each `usage` token stay `null` when the Harness never emitted them; `executorKind` is `claude`, `codex`, `pi`, or `process`.
- `summary`, when present, replaces `task.deliverable.summary`; omitting it leaves the stored Summary unchanged. The Activity report still owns the ordered Activity items independently.
- Activity never changes Task status and is **not** a verdict. It emits `task.activity` when Activity items change and `task.deliverable` when the supplied Summary changes.
- Activity content has no per-item limit in the stored projection; each request stays under the fixed 2 MiB request-body bound. The Worker sends an ordered prefix that fits, and a single item too large for one request is uploaded as a deterministic placeholder for its `seq` with `omittedBytes` in place of its `data` ([bounded uploads](harness-integration.md#upload-and-reads)). Activity items are retained with the Task.
- Finish is posted after the final activity flush.

#### Activity item

Worker uploads and Hub reads share one `ActivityItem`: `seq` (nonnegative integer), `kind` (one of the eleven values below) and `data` (the payload for that kind). The request path identifies the Task. Optional common fields are `sourceType`, `sourceSubtype`, `sourceId` (native strings), `parentSeq` (a known logical parent in this Task) and `timestampMs` (source time in Unix milliseconds). The Hub validates the DTO, existing reporting authority and request bounds. It persists and returns this shape without interpreting any Harness format.

In the table, `?` marks an optional field; readers treat absent and null optional values as unknown. Identifiers, labels and text are strings. Milliseconds, line numbers and counts are integers. A tool payload includes `status` and may include `durationMs`, `isError`, and `progress` (bounded text describing the latest observed progress). Tool status is `running`, `completed` or `incomplete`; `completed` can carry an error. Message and reasoning `status` use the same values to distinguish partial content from a completed block. Only the oversized-item placeholder replaces `data` with the single positive integer field `omittedBytes`, as specified in [bounded uploads](harness-integration.md#upload-and-reads).

| `kind` | `data` fields and meaning |
| --- | --- |
| `lifecycle` | `scope` (`session`, `agent`, `turn`), `phase` (`start`, `end`, `settled`), `stopReason?`, `willRetry?`, `aborted?`. Boolean flags carry source observations. |
| `message` | `role` (`assistant`, `user`, `system`), `status`, `text`, `isSynthetic?` (source-reported boolean). Tool results update the owning call. |
| `reasoning` | `status`, `text?`, `displaySummary?`, `durationMs?`, `estimatedTokens?`. `text` is non-redacted reasoning text the provider emitted, bounded by the Worker; `displaySummary` is a provider-designated summary. The fields are independent, and absent means the provider did not supply that form. A reasoning block can carry only metadata. |
| `command` | Tool fields, `command` (original invocation), `stdout?`, `stderr?`, `output?` (combined output when separate streams are unavailable), `exitCode?`. |
| `fileRead` | Tool fields, `path?`, `startLine?` (one-based), `lineLimit?` (requested maximum). |
| `fileChange` | Tool fields, `files[]` in source order. Each entry has `path`, `action` (`create`, `modify`, `delete`, `rename`, `unknown`), `oldPath?`, `addedLines?` and `deletedLines?`. |
| `toolCall` | Tool fields, `name`, `input?` (structured JSON), `output?` (bounded text). Covers named tools without a specialized kind. |
| `backgroundTask` | `taskId` (Harness task ID scoped to this run), `status` (`running`, `completed`, `incomplete`), `description?`, `reportedStatus?`, `summary?`, `durationMs?`. A completion does not imply success. |
| `notification` | `text`, `action?`, `provider?`, `identifier?`, `url?` for standalone notices such as a published change. |
| `error` | `text`, `code?` when an explicit Harness, stream or turn error carries one. |
| `unknown` | `count` (positive integer). `sourceType` is required on this envelope; `sourceSubtype` identifies an unrecognized nested variant when available. |

### Worker resource metric reporting

`POST /v1/worker/metrics` appends resource samples for the authenticated Worker. The body is
`{ "samples": [sample, …] }` with 1–240 samples ([fixed bounds](storage.md#fixed-constants));
every sample carries the envelope from
[Worker protocol — Worker resource metrics](worker-protocol.md#worker-resource-metrics).

```json
{
  "sampleSeq": 42,
  "sampledAtMs": 1796730000000,
  "intervalMs": 10000,
  "scope": "container",
  "cpu": { "usageCores": 1.25, "capacityCores": 2.0 },
  "memory": { "usedBytes": 1073741824, "capacityBytes": 4294967296 },
  "disk": { "totalBytes": 107374182400, "availableBytes": 53687091200, "readBytesPerSecond": 102400, "writeBytesPerSecond": 204800 }
}
```

The receipt reports the batch outcome:

```json
{ "accepted": 1, "duplicates": 0, "conflicts": [], "latestSampleSeq": 42 }
```

- **Append-only**: every accepted sample is stored independently; a new sample never
  overwrites or erases an older one. The Hub adds `acceptedAtMs` on ingestion and never trusts
  the Worker for that stamp.
- **Idempotent retry**: `(workerId, sampleSeq)` is unique. A retry with identical content is
  counted as a duplicate and changes nothing. Reusing a sequence with different content is
  rejected for that sequence (`conflicts`), while the rest of the batch commits.
- **Latest projection**: `latestSampleSeq` and every latest read use the highest accepted
  `sampleSeq`; an out-of-order or late sample is retained but cannot move the latest view
  backwards. Ordering never uses `sampledAtMs`.
- **Fencing**: the write requires the Worker credential and the current
  `Myrlet-Connection-Id`; a superseded connection receives `409 StaleWrite` and commits
  nothing.
- **Bounded batch**: 1–240 samples and the fixed 2 MiB request body. A batch that inserts at
  least one sample emits one `worker.metrics_reported { workerId, sampleSeq, accepted }`
  invalidation event; the Hub never fans a full Snapshot out per sample.
- **Freshness**: reads project `fresh`, `stale`, or `neverReported` from `acceptedAtMs` and the
  fixed 30-second budget, independently of whether the Worker is connected.

`GET /v1/workers/{id}/metrics/history` returns one bounded page over a requested observation
range. `fromMs` and `toMs` are nonnegative Unix-millisecond bounds (`toMs` defaults to now,
`fromMs` to one hour earlier, and the span may not exceed 30 days); `afterSeq` continues
strictly after a sequence; `limit` is 1–1000 (default 200). Samples are ordered by
`sampleSeq` ascending. The response is
`{ workerId, fromMs, toMs, samples: [sample + acceptedAtMs], nextAfterSeq }`, where
`nextAfterSeq` is `null` on the last page. Unknown, repeated, reversed, or out-of-range query
parameters are `400 InvalidInput`. Worker Detail and the Global Snapshot expose only the
latest sample and freshness; the full history is this route's response.

For `0.1.0` this API is documented only in this architecture section and [Worker protocol — Worker resource metrics](worker-protocol.md#worker-resource-metrics): no Web view renders it yet, so the public guides do not cover it. Add guide coverage only when a client actually displays the metrics.

### Deliverable Artifact and Link reporting

The Task detail response exposes one Deliverable object as defined by [Deliverables](deliverables.md). The Summary is updated through the Activity report; the Result continues to use the Result routes above. Artifact and Link metadata use the Worker-only routes in the route table. Deliverable writes are accepted from the claiming Worker for claimed, `finished`, or `cancelled` Tasks; they never reopen the Task or change its status. This allows a pending upload or Link operation to finish after the Harness exits.

#### Artifact upload

Register or resume an Artifact with:

~~~json
PUT /v1/worker/tasks/{taskId}/deliverable/artifacts/{artifactId}
{
  "name": "architecture.pdf",
  "mediaType": "application/pdf",
  "sizeBytes": 102400,
  "sha256": "..."
}
~~~

- The Worker generates the opaque Artifact ID. The name is a display basename, never a storage path; path separators are rejected. The optional media type is untrusted metadata.
- The response is `ArtifactUploadReceipt { taskId, artifactId, receivedBytes, confirmed }`. Repeating the same ID and metadata is idempotent and reports the current acknowledged prefix. Reusing an ID with different metadata returns `409 ArtifactConflict`.
- Only the claiming Worker may register or upload an Artifact. The Hub checks the Task claim and current connection token on every write.
- An unconfirmed Artifact is not included in Task detail and cannot be downloaded.

Append bytes with:

~~~json
POST /v1/worker/tasks/{taskId}/deliverable/artifacts/{artifactId}/chunks
{
  "offset": 0,
  "dataBase64": "..."
}
~~~

- Chunks are bounded by the fixed decoded chunk limit in [Storage](storage.md#fixed-constants).
- The Hub owns the acknowledged prefix. Each chunk response returns the updated `ArtifactUploadReceipt` and `receivedBytes`. A repeated or overlapping chunk must match the bytes already stored. A gap returns `409 ArtifactOffsetGap`; conflicting bytes return `409 ArtifactConflict`.
- A retry may resend from offset zero. The Hub acknowledges the already accepted prefix and accepts only matching bytes.

Finalize with:

~~~json
POST /v1/worker/tasks/{taskId}/deliverable/artifacts/{artifactId}/finalize
{}
~~~

- The Hub verifies the exact declared byte length and SHA-256, then atomically publishes the file. A mismatch returns `409 ArtifactVerificationFailed` and discards the receiving bytes.
- Repeating finalization for an already confirmed Artifact is idempotent.
- The confirmed Artifact is stored by Hub and exposed in the Task's Deliverable metadata. Its bytes are downloaded separately through `GET /v1/tasks/{taskId}/deliverable/artifacts/{artifactId}`.
- Downloads require full Task read authorization and return `application/octet-stream` with `Content-Disposition: attachment`.

`DELETE /v1/worker/tasks/{taskId}/deliverable/artifacts/{artifactId}` removes a pending or confirmed Artifact and its Hub metadata/file. A changed Deliverable emits the invalidation event described below.

#### Link registration

Register Link metadata with:

~~~json
PUT /v1/worker/tasks/{taskId}/deliverable/links/{linkId}
{
  "title": "Pull request",
  "url": "https://github.com/org/repo/pull/123"
}
~~~

- The Worker generates the opaque Link ID. The URL must be an absolute HTTP(S) URL; the optional title and URL obey the fixed bounds in [Storage](storage.md#fixed-constants).
- Repeating the same ID and metadata is idempotent. Reusing an ID with different metadata returns `409 LinkConflict`.
- `DELETE /v1/worker/tasks/{taskId}/deliverable/links/{linkId}` removes the Link.
- Links store metadata only. Hub never fetches, proxies, mirrors, or caches the linked resource.

#### Errors and invalidation

- `400 InvalidInput` — invalid Artifact filename/media-type metadata or invalid Link URL/title.
- `404 NotFound` — missing Task outside the caller's visibility, or an Artifact that is absent or not yet confirmed.
- `409 ArtifactConflict` — an Artifact ID is reused with different metadata or bytes.
- `409 ArtifactOffsetGap` — a chunk starts beyond the acknowledged prefix.
- `409 ArtifactVerificationFailed` — final byte length or SHA-256 does not match the registration.
- `409 ArtifactLimitExceeded` / `409 LinkLimitExceeded` — the per-Task collection limit is reached.
- `413 ArtifactTooLarge` — a file, aggregate Task total, or chunk exceeds its fixed size bound.
- `409 LinkConflict` — a Link ID is reused with different metadata.

Any change to Summary, Result, Artifact metadata, or Link metadata emits `task.deliverable { taskId }`. This includes Result-originated changes and Result clears; the payload has no source-specific fields. The event is an invalidation hint; clients refresh Task detail. Activity item changes continue to emit `task.activity`. Event payloads never contain Result text, Link URLs, Artifact metadata, or Artifact bytes.

### Raw Task archive

The exact Harness stdout bytes are preserved separately from the Activity projection. Wire shapes:

```json
// POST /v1/worker/tasks/{taskId}/archive/chunks
{ "offset": 0, "dataBase64": "H4sI…" }
```

```json
// 200 receipt
{ "taskId": "task_…", "receivedBytes": 524288, "confirmed": false }
```

- `offset` is a byte offset in the gzip stream. A chunk at or overlapping the acknowledged prefix must match its stored bytes; it then extends the prefix or is an idempotent duplicate. An offset-zero chunk that conflicts with an unconfirmed prefix replaces it, so a changed or corrupt partial transfer converges. A gap returns `409 ArchiveOffsetGap`; a conflict above offset zero returns `409 ArchiveConflict`. A chunk may not exceed `MAX_ARCHIVE_CHUNK_BYTES`, and the total compressed stream may not exceed `MAX_ARCHIVE_COMPRESSED_BYTES` (see [Storage and configuration](storage.md#fixed-constants)); a larger decoded chunk is `400 InvalidInput` and an over-bound stream is `413 ArchiveTooLarge`.
- Once confirmed, later chunks are ignored and the archive is immutable.

```json
// POST /v1/worker/tasks/{taskId}/archive/finalize
{ "rawLength": 1048576, "rawSha256": "…64 lowercase hex…" }
```

```json
// 200 receipt
{ "taskId": "task_…", "confirmed": true }
```

- The Hub rejects a declared `rawLength` above `MAX_ARCHIVE_UNCOMPRESSED_BYTES` with `413 ArchiveTooLarge`, then decompresses its stored stream within the fixed bounds and verifies both the uncompressed length and SHA-256 **before** confirming. A mismatch is `409 ArchiveVerificationFailed` and discards the receiving bytes. A repeated finalization with the same declaration is an idempotent duplicate; a different declaration is `409 ArchiveConflict`.
- Confirmation emits one `task.archive` invalidation event.
- `GET /v1/tasks/{taskId}/archive` returns the exact uncompressed bytes (`application/octet-stream`) with the full Task read boundary. An absent or unconfirmed archive is `404 NotFound`. The bytes are never embedded in Task detail, a Task summary, the Snapshot, or a related summary.
- A confirmed or partial archive is never deleted by Hub retention; the Hub does not physically delete Task-associated data. Only the Worker's local runtime directory follows the archive lifecycle ([Storage — Worker Task-directory retention](storage.md#worker-task-directory-retention)).

The Activity model, field sources, token normalization, and the not-collected list are owned by [Harness integration — Activity capture](harness-integration.md#activity-capture).

## Global Snapshot

`GET /v1/snapshot` builds a consistent read from Hub SQLite and in-memory Worker connection state without calling Workers synchronously. It returns:

- `schemaVersion` (`"myrlet.snapshot/v1"`), `generatedAtMs`, `eventCursor`, and `tasksTruncated` (boolean + total count when Task summaries exceed the Snapshot page bound of 500 per [Storage and configuration](storage.md#fixed-constants));
- connected/disconnected Workers with approval status, permission tier, Hub-stored `name` and `roles`, scheduling inventory (`slots`, `capabilities`, ordered `executors` with their advisory `models`, and the derived `unknownCapabilities` list), observation timestamps, and a `metrics` projection carrying only the latest accepted resource sample plus `freshness`. The Snapshot never embeds raw metric history and never calls a Worker. The Snapshot is a bounded, potentially stale **observation** read model, not a concurrency authority;
- Task summaries (status, hierarchy, `spaceId`, `dependencies`, `blockedBy`, claim summary, `progressSummary`, `activityCount`, and the lifecycle stamp `archivedAtMs`). Summaries never carry Activity item bodies, Deliverable contents or metadata, or any claim-captured context.

The archival maintenance sweep writes only the `archivedAtMs` lifecycle stamp; it is not a Task status transition and emits no invalidation event. A long-lived client learns a newly archived stamp on its next Snapshot refresh.

Snapshot is purely observational and never reserves capacity.

## Hub operations statistics

`GET /v1/stats` is a lightweight, read-only operational overview for Owner/Admin. It keeps no new table and no counter state: every field is computed from the existing `tasks` and `workers` rows plus the in-memory live-connection map, so it cannot drift from the authoritative store.

```json
{
  "generatedAtMs": 1764070000500,
  "workers": { "online": 2, "offline": 1, "pendingApproval": 1 },
  "tasks": { "draft": 1, "held": 3, "queued": 1, "dispatched": 2, "finished": 40, "cancelled": 4 },
  "totals": { "tasks": 51 },
  "queued": { "count": 1, "oldestQueuedForMs": 42000, "dependencyReady": 1 }
}
```

- `workers.online` counts live connections; `workers.offline` is enrolled minus online; `workers.pendingApproval` counts approved-pending Workers regardless of connectivity.
- `tasks` counts Tasks per stored status, including `draft`; `totals.tasks` is their sum.
- `queued` summarises only the `queued` backlog; drafts are never counted there. It reports `count`, `oldestQueuedForMs` (time since the oldest `queued` Task was created, `null` when none; time spent `held` before queuing is included because no queue-entry timestamp is stored), and `dependencyReady` (queued Tasks whose declared dependencies are all `finished`). `dependencyReady` is only the dependency condition: it deliberately ignores Worker connectivity, approval, Slots, and capability fit, so it is never a claimability verdict. The backlog is computed from stored state; it is an observation, not a scheduling promise.

## Worker Detail
`GET /v1/workers/{id}` is the Hub's authoritative administrative view of one Worker. Alongside the Snapshot fields it returns the Worker's reported inventory (`slots`, `capabilities`, ordered `executors` with their advisory `models`) with its derived `unknownCapabilities`, its Hub-stored `name` and `roles`, its `metrics` projection (latest accepted resource sample and `freshness`; never the raw history), and its claimable Task IDs. Owner and Admin views are differentiated: Owner sees operational status and scheduling-relevant inventory, while Admin additionally sees administration-only fields.

## Event Log and SSE

Hub writes one row per committed event to a single append-only `hub_events(seq INTEGER PRIMARY KEY AUTOINCREMENT, kind, payload_json, created_at_ms)` table inside each state-transition transaction, then immediately publishes **every** event that transaction committed — zero, one, or several, in durable sequence order — to an in-process `broadcast` channel after commit. A transaction that rolls back publishes nothing. There is no separate multi-table polling Outbox worker.

- Kinds are complete against the store's `EVENT_*` constants: the Task lifecycle transitions `task.created`, `task.queued`, `task.updated`, `task.dispatched`, `task.finished`, and `task.cancelled`; `task.owner_changed`; `task.progress { taskId, observedAtMs, receivedAtMs }`; `task.activity`; `task.deliverable`; `task.archive`; `task.cancel_reported { taskId, state, reason }`; `capability.changed { name, removed }`; `space.changed { id, removed }`; Worker trust changes `worker.paired { workerId, approval }`, `worker.approved { workerId, approval, changed }`, `worker.rotated { workerId }`, `worker.revoked { workerId }`, `worker.updated { workerId, changedFields }`, `worker.inventory_reported { workerId }`, and `worker.metrics_reported { workerId, sampleSeq, accepted }`; the Security & Trust policy change `settings.security_trust { requireWorkerApproval }`; and Admin trust changes `admin.credential_revoked { credentialId }` and `admin.web_token_changed` (no secret material). A draft creation emits `task.created` with `status: "draft"`. A manual trigger emits `task.updated` with the released status and `task.queued` when readiness is satisfied; a repeat trigger also emits `task.created` for the successor draft. No separate trigger event kind exists.
- `task.owner_changed` payload: `{ taskId, previousOwnerWorkerId, ownerWorkerId, byAdmin }`. It is written on every takeover. The fixed retention window and the single stored owner make this a bounded record, not a permanent audit trail.
- Deleting an `admin_credentials` row commits `admin.credential_revoked { credentialId }`; rotating or clearing the single shared Web login credential (`web_admin_token_hash`, whichever mode) commits `admin.web_token_changed` and deletes every `web_admin_sessions` row in the same transaction. Logging out one browser session deletes just that `web_admin_sessions` row and, when it existed, commits the same `admin.web_token_changed` invalidation so Admin streams revalidate promptly; streams of other sessions revalidate successfully and keep running. Revoke-all commits both invalidations. These events contain no secret material and are published only after the state transaction commits.
- Admin SSE handlers subscribe to the in-process event broadcast before their initial authorization check and replay. They revalidate the original credential on a matching invalidation before writing another protected frame; a stream whose subscription reports lag/closure terminates fail-closed. The 60-second safety tick is a backstop, not the primary revocation mechanism. A revoked credential is rejected for new requests immediately after commit.
- SSE frames are **invalidation hints**, not authoritative state. Clients refresh Snapshot or Task detail when needed.
- Clients reconnect with `Last-Event-ID` (or `?cursor=<seq>`). Hub backfills from `hub_events` up to the fixed retention window of 10,000 events (see [Storage and configuration](storage.md#fixed-constants)); if the cursor falls behind retention, Hub fails closed with `410 CursorExpired` so the client reloads `GET /v1/snapshot`. A cursor ahead of the latest committed sequence returns `400 InvalidInput`.

## Ingress Bounds and Shutdown

- Authenticated routes verify the bearer token or browser session cookie **before** reading/parsing request bodies (`401` on invalid credentials). `POST /v1/auth/web/login` is the sole bounded-body exception because the submitted Web login credential is the secret being verified; it requires same-origin `Origin`, enforces the 8 KiB form limit, reads that body outside the global command pool before taking a four-slot KDF permit, keeps the permit with the blocking derivation, and never logs the body. Device polling authenticates `Authorization: Device <deviceCode>` before reading a body and has no body.
- Command requests enforce fixed bounds: 2 MiB max body, 1 MiB for Bundle import, 30 s timeout, 128 concurrent requests (over-limit returns `413` / `408` / `503`). The raw archive and Artifact download routes use a separate fixed pool of 4 concurrent downloads, because each may buffer up to the fixed 128 MiB byte bound. Their 30 s timeout bounds response preparation only (the Store load and blocking verification); the streamed body is bounded by holding the download permit for its lifetime, and a timed-out preparation keeps that permit until any still-running blocking work exits. `/health`, `/v1/health`, SSE, and WSS are excluded from request timeout and concurrency permits. These are not configurable (see [Storage and configuration](storage.md#fixed-constants)).
- On `SIGTERM` / `SIGINT`, Hub stops admitting new mutations, drains in-flight requests up to `shutdownTimeoutMs` in `hub.yaml` (default 30 s per [Overridable defaults](storage.md#overridable-defaults)), and closes sockets cleanly without fabricating terminal Task outcomes.
