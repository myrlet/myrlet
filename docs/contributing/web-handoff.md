# Web UI Contract Handoff

This is the transitional handoff from the Rust backend consolidation ([#293](https://github.com/myrlet/myrlet/issues/293)) to the separate Web UI work. It maps the contract a UI built against baseline `4ee62bb2` relies on to the contract the Hub serves after the cutover. The normative rules stay in the [Hub API](../architecture/hub-api.md) and the [Task model](../architecture/task-model.md); this file states only what changed and links there. Delete it once the Web client, types, fixtures and tests have adopted the new contract.

There are no compatibility routes, aliases or dual formats. The backend work leaves `apps/web` unchanged. Existing Web tests can pass against old fixtures while the shared Rust fixture test fails. Adoption and a coordinated build are required before deployment. See [Shared fixture mismatches](#shared-fixture-mismatches).

## Examples

[`web-handoff/`](web-handoff/) holds one JSON example per shape. [`crates/protocol/tests/web_handoff.rs`](../../crates/protocol/tests/web_handoff.rs) round-trips every response example through its Rust DTO and validates every request example, so the files can be copied into Web fixtures as they are. Event `payload` objects and error `message` strings are illustrative: key on `kind`, the HTTP status and `error`.

| File | Rust DTO | Served by |
| --- | --- | --- |
| [`snapshot.json`](web-handoff/snapshot.json) | `GlobalSnapshot` | `GET /v1/snapshot` |
| [`task-list.json`](web-handoff/task-list.json) | `TaskListResponse` | `GET /v1/tasks?parentTaskId=…&limit=2` |
| [`task-record.json`](web-handoff/task-record.json) | `TaskRecord`, execution | `task` in `GET /v1/tasks/{id}` and `/tree` |
| [`task-record-coordination.json`](web-handoff/task-record-coordination.json) | `TaskRecord`, coordination | same |
| [`task-read.json`](web-handoff/task-read.json) | `TaskReadResponse[]`, full then related | `GET /v1/tasks/{id}` |
| [`activity-page.json`](web-handoff/activity-page.json) | `ActivityPage`, every kind once | `GET /v1/tasks/{id}/activity` |
| [`hub-events.json`](web-handoff/hub-events.json) | `HubEventEnvelope[]`, every kind once | `GET /v1/events` |
| [`requests.json`](web-handoff/requests.json) | `TaskDefinition`, `PendingTaskUpdate[]`, `CancelTaskRequest`, `TaskBundleImportRequest`, `TaskControlRequest[]` | Task writes |
| [`receipts.json`](web-handoff/receipts.json) | `SubmitTaskResponse`, `TaskReceipt`, `TriggerTaskResponse`, `TaskBundleImportResponse` | Task writes |
| [`control-replies.json`](web-handoff/control-replies.json) | `TaskControlReply[]` | `POST /v1/tasks/{id}/control` |
| [`errors.json`](web-handoff/errors.json) | `ErrorResponse` in `body` | new or changed failures |

## What breaks first

1. **Live updates stop silently.** Frames carry no `id:` line and the envelope has no `seq`. The current `parseEventFrame` in `apps/web/src/api/events.ts` returns `null` for such a frame, so every hint is dropped without an error.
2. **`status` is no longer always one of six values.** Every Task projection carries `kind` and `status` together; a coordination Task reports `pending`, `active` or `finished`.
3. **Activity kinds `command`, `fileRead` and `fileChange` are gone**, and an oversized item is its own `omitted` kind.
4. **`eventCursor` is gone** from the Snapshot and the Task list, and `410 CursorExpired` no longer exists. Sending `Last-Event-ID` or any query parameter to `GET /v1/events` is `400 InvalidInput`.
5. **Task writes return receipts**, not full Task records. The current Web client sends no Task writes, so this matters when it starts to.

## Routes

Only these routes changed. Every other path and method is unchanged, including `/v1/workers`, `/v1/workers/{id}` and its `metrics/history`, `rotate`, `revoke` and `approve` routes.

| Before | After | Note |
| --- | --- | --- |
| `GET /health` | removed | Use `GET /v1/health`; its body is unchanged. |
| `POST /v1/pair` | `POST /v1/worker/pair` | Worker only. |
| `GET /v1/workers/connect` | `GET /v1/worker/connect` | Worker WSS upgrade. |
| `POST /v1/workers/claim` | `POST /v1/worker/claim` | Worker only; the response is now `{ taskId, slotId, executorKind, task: TaskDefinition, context }`. |
| `POST /v1/tasks/{id}` | `PATCH /v1/tasks/{id}` | Partial merge; returns a `TaskReceipt`. `POST` answers `405` with `Allow: GET, HEAD, PATCH`. |
| `POST /v1/tasks/{id}/finish` | removed | Coordination state is derived. The path answers `404 NotFound`. |
| `GET /v1/events` with `?cursor=` or `Last-Event-ID` | `GET /v1/events` without parameters | Live hints only. See [Live invalidation and refresh](#live-invalidation-and-refresh). |
| `POST /v1/worker/tasks/{taskId}/archive/chunks` and `/finalize` | `PUT /v1/worker/tasks/{taskId}/archive` | Worker only; one binary body. |
| `PUT …/deliverable/artifacts/{artifactId}` (JSON registration), `POST …/chunks`, `POST …/finalize` | `PUT …/deliverable/artifacts/{artifactId}` | Worker only; one binary body with metadata in the query. |

Changed bodies on unchanged paths:

| Route | Before | After |
| --- | --- | --- |
| `GET /v1/snapshot` | `eventCursor` | removed; `tasks[]` gain `kind` |
| `GET /v1/tasks` | `eventCursor` | removed; `tasks[]` gain `kind` |
| `GET /v1/tasks/{id}`, `/tree` | `status` | `kind` and `status` on `task`, `related[]` and `summary`; `task.task.kind` |
| `POST /v1/tasks` | `201 { task: TaskRecord, eligible }` | `201 { task: TaskReceipt, eligible }`; the body accepts `kind` |
| `POST /v1/tasks/drafts` | `201 TaskRecord` | `201 TaskReceipt` |
| `POST /v1/tasks/{id}/cancel`, `/owner` | `200 TaskRecord` | `200 TaskReceipt` |
| `POST /v1/task-bundles/import` | `tasks: TaskRecord[]` | `tasks: TaskReceipt[]` in input order |
| `POST /v1/tasks/{id}/trigger` | `TriggerTaskResponse` | unchanged |
| `GET /v1/tasks/{id}/activity` | eleven kinds | nine kinds; pages are also bounded by bytes |
| `POST /v1/tasks/{id}/control` | reasons include `heldByWorker`, `queueFull` | both removed |

## Task kind and state

The rules are owned by [Task model — Coordination-only Parents](../architecture/task-model.md#coordination-only-parents).

| `kind` | `status` values | Source |
| --- | --- | --- |
| `execution` (default) | `draft`, `held`, `queued`, `dispatched`, `finished`, `cancelled` | stored lifecycle, unchanged |
| `coordination` | `pending`, `active`, `finished` | derived from children on every read |

- `kind` and `status` appear side by side on `TaskRecord`, on the Snapshot and list summary, and on the related summary. `TaskRecord.task.kind` repeats the submitted kind. Branch on `kind` before `status`: `finished` exists in both vocabularies and means different things.
- A coordination Task has no claim, Slot, run, Progress, Activity, Deliverable content or cancel state. Its `terminalAtMs`, `finishedAtMs` and `archivedAtMs` stay `null` even while it displays `finished`, so `archived=only` never returns it.
- The Hub derives the state from all children, including those outside the Snapshot's 500-Task page. Use the served value; do not recompute it from a possibly truncated list.
- No event names a group when a child changes. A `task.*` hint names the child, so refresh the Snapshot or list to pick up the group's state and counts.
- `subtree` counters, `GET /v1/stats` Task counts and the `status` list filter count executions only. A group is not in its own `subtree.total`; an execution is. Unfiltered lists and the Snapshot include both kinds, and the list has no `kind` filter.
- `dependencies` and `blockedBy` only ever name executions.
- A group accepts `PATCH` of its descriptive fields and ownership takeover. Cancel, trigger and control answer `409 InvalidTransition`; a coordination draft, or one with dependencies, routing, execution options or `repeat`, is `400 InvalidInput`; naming a group in another Task's `dependencies` is `400 InvalidInput`.

The Snapshot Task array, list and tree can stop at 2 MiB before their item limit. Follow `nextCursor` on the list even when a page is short. For a truncated Snapshot, page the list. For a truncated tree, page by `parentTaskId` and fetch the details you need.

## Task writes and receipts

`TaskReceipt` is `{ id, status, ownerWorkerId }` at commit time. `status` is `null` for a coordination Task. Replaying an `Idempotency-Key` returns the original receipt even after the Task changed, so a receipt is never display state.

**Replacement read:** after any write, read `GET /v1/tasks/{id}` for the record, or wait for the `task.*` hint and refresh as below. A bundle import returns receipts, a reference map and eligible IDs. Read the tree with `GET /v1/tasks/{rootId}/tree` or the list with `parentTaskId`.

`PATCH /v1/tasks/{id}` merges inside one Hub transaction. Send only the members to change; never read, modify and write back a whole `routing` or `execution` object.

| Member | Omitted | `null` | Value |
| --- | --- | --- | --- |
| `input`, `expectedOutput`, `routing.preferredWorkerId`, `routing.preferredRole`, `routing.preferredExecutorKind`, `execution.preferredModel`, `execution.timeoutSeconds` | unchanged | cleared | set |
| `title`, `prompt`, `spaceId`, `repeat`, `execution.completionPolicy` | unchanged | unchanged | set |
| `dependencies`, `tags`, `externalReferences`, `metadata`, `routing.requiredCapabilities`, `execution.parameters` | unchanged | unchanged | replaces the whole collection |

`kind`, `parentTaskId`, `sourceTaskId` and `clientRef` are immutable and rejected as unknown fields. Dependency edges are rewritten and readiness recomputed only when `dependencies` actually changes. `routing.requiredCapabilities` now allows at most 16 valid capability names, down from 32. Other edit rules are in [Edits to an unclaimed Task](../architecture/task-model.md#edits-to-an-unclaimed-task).

## Live invalidation and refresh

The contract is owned by [Hub API — Live invalidation](../architecture/hub-api.md#live-invalidation). The Hub's committed state is authoritative; SSE is a best-effort hint channel with no replay, sequence, ordering or delivery guarantee.

```text
event: task.finished
data: {"kind":"task.finished","createdAtMs":1797120300000,"payload":{"taskId":"ABCDEFGHJKMNPQ01","status":"finished"}}
```

Frames have `event:` and `data:` only, plus `:` keep-alive comments. Parse `data` and dispatch on `kind`; never require `id:` or `seq`.

**Connect and reconnect.** Open `GET /v1/events` with no `Last-Event-ID` and no query. Once the response is `200` the subscription is live, so fetch `GET /v1/snapshot` and refetch every visible detail, Activity and metrics query after that point, never before. Do the same on every reconnect, on tab visibility recovery and on explicit reload.

**While connected.** Treat each event as "this resource changed". Never patch local state from `payload`. Keep at most one request in flight per resource, and if a hint arrives during that request, run it once more afterwards. A short debounce is a client choice.

| Hint | Refetch |
| --- | --- |
| `task.created`, `task.queued`, `task.updated`, `task.dispatched`, `task.finished`, `task.cancelled`, `task.owner_changed`, `task.cancel_reported` | Snapshot or visible list (group state, `subtree`, `blockedBy`); the open Task detail and tree |
| `task.progress` | open Task detail when `payload.taskId` matches; Snapshot for `progressSummary` |
| `task.deliverable` | open Task detail when it matches |
| `task.activity` | that Task's Activity pages; Snapshot for `activityCount` |
| `task.archive` | archive availability for that Task |
| `worker.*` except metrics | Snapshot or `GET /v1/workers`; the open Worker detail |
| `worker.metrics_reported` | the Worker's latest sample; the open metrics history |
| `space.changed`, `capability.changed`, `settings.security_trust`, `admin.credential_revoked` | that catalog, setting or credential list |
| `admin.web_token_changed` | a session was deleted or the shared credential changed. Recheck the current session and show login on `401` |

**Stream end.** The Hub closes the stream on shutdown, when the credential or session stops authorizing global reads (rechecked on admission, relevant trust changes and every 60 seconds), and when a subscriber falls more than 128 hints behind. All three look like a normal end of stream. Reconnect with backoff and run the connect sequence; a `401` on reconnect means sign in again. The `cursor_expired` outcome and its handler have no remaining trigger.

The archival sweep still emits no hint; `archivedAtMs` appears on the next Snapshot refresh.

## Activity

Shapes are owned by [Hub API — Activity item](../architecture/hub-api.md#activity-item) and the [Rust enum](../../crates/protocol/src/activity.rs).

- `kind` is one of `lifecycle`, `message`, `reasoning`, `toolCall`, `backgroundTask`, `notification`, `error`, `unknown`, `omitted`. `kind` and `data` are one tagged pair, so a mismatched pair cannot be served.
- Shell commands, file reads and file edits are `toolCall` items carrying the Harness's native `name`, optional `input`, `output`, `isError`, `durationMs` and `progress`. `stdout`, `stderr`, `exitCode`, `path`, per-file actions and added or deleted line counts are no longer projected. Treat `name` as display text; the vocabulary differs per Harness.
- An oversized item is `{ "kind": "omitted", "data": { "omittedBytes": n } }`. It no longer keeps the original kind.
- Activity is observational. Items can arrive late, out of order or not at all, and `seq` has gaps. An item can be replaced in place under the same `seq`, so refetch from the start to see earlier updates. Do not infer completeness, Task state or outcome from it.
- `GET /v1/tasks/{id}/activity` keeps `after` (exclusive) and `limit`. A page also ends at 2 MiB of encoded items, so `truncated` can be `true` below `limit`; continue with `nextSeq`, which is `null` on the last page.
- Full original output is the [raw archive](../architecture/hub-api.md#raw-task-archive) download.

## Worker metrics

The DTOs and both read routes are unchanged. Use `online` for connectivity. The Hub persists `lastSeenAtMs` at most once a minute during a live session and attempts a final write on disconnect. Samples are best effort: a Worker no longer spools samples while offline, so history has gaps for offline periods. Render gaps as gaps. `sampleSeq` is a wall-clock-based key; it orders samples and pages history but is not a counter. See [Worker Resource Metrics](../architecture/worker-protocol.md#worker-resource-metrics).

## Files

Download routes, authorization, `Content-Length` and the quoted SHA-256 `ETag` are unchanged: `GET /v1/tasks/{id}/archive` and `GET /v1/tasks/{taskId}/deliverable/artifacts/{artifactId}`.

- An Artifact enters `deliverable.artifacts` only after the Hub received the whole file and verified its length and digest. There is no partial state and `receivedBytes` is gone, so upload progress cannot be shown.
- Listed metadata no longer guarantees a download. The Hub keeps confirmed metadata when the stored file is missing or fails verification and answers `404 NotFound` for the bytes. Show the Artifact as unavailable instead of removing it.
- The archive is published independently of Finish and can appear after a Task is `finished` or `cancelled`. The download answers `404` until then; `task.archive` is the hint to retry.
- Upload details are Worker-only and owned by [Artifact upload](../architecture/hub-api.md#artifact-upload).

## Live control

`POST /v1/tasks/{id}/control` keeps its request and reply envelope ([Live Task control](../architecture/hub-api.md#live-task-control)). The Worker no longer holds or queues Append messages:

- `accepted` now always means the Harness took the input or Close was latched. The `heldByWorker` caveat and the `queueFull` reason are removed.
- A delivery the Harness does not offer natively answers `unsupported` (`notSupported`) immediately. Which Harness supports `steer`, `followUp` and idle Append is in the capability table under [Interactive execution](../architecture/harness-integration.md#interactive-execution). Offer the control, show the answer, and do not retry automatically.
- The outcome and reason vocabulary is in [Live Harness Control](../architecture/worker-protocol.md#live-harness-control).

## Errors

The body shape is unchanged ([Error body](../architecture/hub-api.md#error-body)). [`errors.json`](web-handoff/errors.json) lists each new or changed failure.

| Change | Detail |
| --- | --- |
| Removed codes | `410 CursorExpired`, `409 ArchiveOffsetGap`, `409 ArtifactOffsetGap` |
| `GET /v1/events` | `Last-Event-ID` or any query parameter is `400 InvalidInput` with `param` |
| Coordination Tasks | `400 InvalidInput` for an invalid definition or dependency; `409 InvalidTransition` for cancel, trigger and control |
| Removed routes | `404 NotFound` for `/v1/tasks/{id}/finish`; `405 MethodNotAllowed` for `POST /v1/tasks/{id}` |
| Control reasons | `heldByWorker` and `queueFull` removed |

## Shared fixture mismatches

`apps/web/src/test/fixtures/protocol/` belongs to the UI owner and is unchanged. Against the current Rust DTOs, `crates/protocol/tests/web_contract.rs` is expected to fail until these are updated:

| Fixture | Mismatch |
| --- | --- |
| `task-record.json` | no top-level `kind` (decode fails); `task` has no `kind` (re-encodes with `"kind": "execution"`) |
| `task-read.json` | the same for `task`; `related[]` and `summary` have no `kind` |
| `snapshot-task-summary.json` | no `kind` |
| `snapshot.json` | has `eventCursor`; `tasks[]` have no `kind` |
| `hub-event.json` | every envelope has `seq` |
| `worker-inventory.json` | none |

The `hub-event.json` kind list still equals the emitted kinds. Several of its payloads already differed from the emitters before this work and are not checked, because `payload` is opaque JSON: `task.activity` has `seq`, `task.updated` has `changedFields`, `admin.credential_revoked` has `revokedCredentialCount` instead of `credentialId`, `worker.approved` lacks `approval` and `changed`, and the lifecycle hints lack `status`. [`hub-events.json`](web-handoff/hub-events.json) shows the emitted payloads.

Web sources that depend on the removed shapes: `api/events.ts` (`seq`, `id:`, `Last-Event-ID`, `410`), `api/types.ts` (`eventCursor`, the `TaskStatus` union, Activity kinds), `components/taskDetail/ActivityRow.tsx` (`command`, `fileChange`, `exitCode`), and every `task.status === …` comparison that must first branch on `kind`.
