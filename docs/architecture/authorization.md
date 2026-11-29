# Authorization and Worker Trust

Myrlet secures its own control plane (HTTP, SSE, WSS, and Myrlet-owned files). It does **not** sandbox Harnesses or manage Harness Provider Credentials.

## Principals and Permission Tiers

V1 has two principal kinds and three permission tiers. The `worker` and `owner` tiers use the **same Worker principal and credential**; `admin` is a separate system principal.

| Permission tier | Principal / credential | Authority |
| --- | --- | --- |
| `worker` | Worker principal authenticated by its Hub-issued bearer credential | Execute Tasks it claims, read its claimed Task and direct related-Task summaries, and report its own execution state. |
| `owner` | The same Worker principal and credential, with an Admin-assigned tier | All Worker permissions, global Task reads, Task coordination subject to Task ownership, and read-only observation of Worker and Worker-reported Agent runtime state. |
| `admin` | Admin principal authenticated by `MYRLET_ADMIN_TOKEN` | Global Task coordination plus Worker, credential, permission-tier, Hub, and system administration. |

The `owner` tier is an authorization level on a Worker identity, **not a separate Agent identity**. A Worker credential authenticates `workerId`; the Hub loads the Worker's permission tier from server-controlled state. The client cannot select or elevate its tier. A newly paired Worker defaults to `worker`; only Admin may promote or demote it to `owner`. The `admin` tier is never assigned to a Worker.

All Agents, Harnesses, and execution processes running within one Worker share that Worker's complete Myrlet authority. Agent IDs and Harness/session identifiers may be used for local correlation or reported observability, but they are not authorization principals. Myrlet does not claim to isolate Agents that share one Worker runtime and credential.

Rules:
- Hub stores only **SHA-256 verifiers** (never plaintext Worker tokens or pairing codes) and compares verifiers in constant time.
- Authentication runs **before** request bodies are buffered or parsed (`401` on missing, invalid, or revoked credentials).
- Credentials in URL query parameters are forbidden.
- Any approved Worker credential, at either the `worker` or `owner` tier, may use Worker-bound WSS and claim an eligible `queued` Task. Progress, Result, Finish, and Activity are limited to Tasks that Worker claimed.
- Owner-tier credentials additionally authorize global Task reads and Task coordination writes subject to Task ownership, plus Worker/Agent observability, but never Worker administration.
- Admin credentials authorize global reads, Task coordination, and system administration. They **cannot spoof** Worker claims, Progress, Result, Finish, Activity, cancellation acknowledgements, or WSS connections; those operations must originate from the claiming Worker credential. The Admin principal is excluded before Worker-verifier lookup, so a token collision (an Admin token equal to a stored Worker credential) still cannot authenticate as a Worker.
- A long-lived global SSE stream checks authorization before emitting protected events, using two independent paths:
  - **Event-driven.** It subscribes to trust-change signals before authenticating, rechecks once before replay begins, and rechecks whenever a trust signal for its Worker arrives (including a lagged receiver, which forces a recheck). A trust event about the stream's own Worker is held until that recheck passes, so it is never emitted after authority is lost.
  - **Periodic fallback.** A 60-second safety tick revalidates the same original credential, covering changes that publish no trust signal (for example an out-of-band store write). The tick runs for the whole stream lifecycle: during backfill replay as well as live streaming, so a long replay cannot delay it.
  - A Worker stream ends when the credential is revoked or rotated, its identity changes, or its tier is no longer `owner`; the Admin principal is permanent for the life of its token and never queries the store. The same checks apply to replayed and live events.
  - This is not atomic revocation. Frames already written to the transport before the change are delivered data and cannot be recalled, and an event can be delivered up to one tick interval after a change that has not yet been observed; the guarantee covers events not yet emitted.
- Browser Clients keep the Admin token in memory only (never in `localStorage`, URLs, or packaged Web assets) and default to same-origin Hub hosting with a restrictive CSP.

## Permission Tiers

### Worker — execution

A `worker` principal may:
- Read a Task it claimed (`claimedWorkerId` matches its authenticated `workerId`), including that Task's execution context, latest Progress, Result, and activity.
- Read the direct related-Task summaries defined below.
- Claim eligible Tasks and report Progress, Result, Finish, and Activity for Tasks it claimed.
- Respond to cancellation for its own Tasks through the Worker protocol.

It may not list or inspect unrelated Tasks, read global events or other Workers, create or coordinate Tasks, alter Task definitions or relationships, or administer Workers and Hub configuration. **A claim grants no Task authority**: the claiming Worker executes the Task and does not decompose or manage it.

### Owner — global Task reads, coordination subject to ownership

An `owner` principal includes all Worker permissions and may:
- Read all Tasks, Task relationships, blockers, claims, executions, Progress, Results, Summaries, and Tool Calls.
- Use Task coordination operations subject to **Task ownership**: create a Root Task; manage a Task it effectively owns or whose ancestor it effectively owns (edit, cancel, coordination-finish, create children); take ownership via `POST /v1/tasks/{id}/owner`.
- Read all Worker operational status and scheduling-relevant inventory, including connectivity, health/availability, Slots, capabilities, Executor kinds, and the Worker's `name` and `roles`.
- Read internal Agent runtime state when it is reported by the Worker.

Owner is observational and coordinative with respect to Workers. It cannot enroll, approve, revoke, rotate, or otherwise administer a Worker; change Worker capabilities, name/roles, or inventory; issue or revoke credentials; change permission tiers; or modify Hub/system/security configuration.

This tier does not add a separate dispatch or Task Assignment API. Workers still claim queued Tasks under the existing Task Model; `preferredWorkerId` remains a soft preference, not an assignment or read grant.

### Admin — system administration

The Admin principal can perform all global Task reads and every Task coordination operation, and additionally:
- Enroll, approve, and revoke Workers through the supported trust operations.
- Issue, rotate, and revoke Worker credentials.
- Set a Worker's permission tier to `worker` or `owner`, and set its display `name` and `roles`, through `PATCH /v1/workers/{id}`.
- Read Worker-reported scheduling inventory; this does not write to the Worker's local `worker.yaml` or manage Harness configuration.
- Modify Hub and system configuration, including security-related settings.

Admin remains a distinct principal and cannot impersonate a Worker for Worker-originated execution operations.

## Task Ownership

Ownership is a coordination boundary between Workers; per-Agent identity stays out of scope.

- The owner of a Task is the Worker recorded in its stored `ownerWorkerId`. All Agents on that Worker share it.
- A Task submitted with a Worker credential is owned by that Worker; a Task submitted by the Admin has no owner.
- **Authority inherits down the tree**: A Worker W may manage Task T iff W is the effective owner of T or of any ancestor of T. Managing covers creating a child under T, editing T, cancelling T, and coordination-finishing T. A Bundle imported under an existing parent requires authority on that parent; imported Tasks are owned by the importer.
- Any owner-tier Worker may create a Root Task. **Takeover**: any owner-tier Worker may become owner of a Task via `POST /v1/tasks/{id}/owner`. Takeover is unconditional by design: ownership is a coordination boundary that prevents accidental cross-Worker writes, not an isolation boundary against another owner-tier Worker. Each takeover appends `task.owner_changed { taskId, previousOwnerWorkerId, ownerWorkerId, byAdmin }` to the Hub event log. Accepted limitation: events live only within the fixed retention window and the Task keeps only its current owner, so this is not a permanent audit trail.
- **Stored vs effective owner**: `ownerWorkerId` is the stored owner and may point at a revoked or demoted Worker. Authority comes only from an effective owner: the stored owner while it is unrevoked and owner-tier. A revoked or demoted owner keeps the record but loses its write authority; another owner-tier Worker takes over, or the Admin acts.
- **Denial**: an owner-tier Worker without authority on the Task receives `403 NotTaskOwner` with no tier fields; `requiredTier` / `currentTier` remain for tier denials only.
- The Admin may perform every Task coordination action.

## Task Read Visibility

For authorization, a Task is assigned to a Worker when that Worker claims it (`claimedWorkerId`). A Task's `preferredWorkerId` is a routing preference and grants no read access.

A `worker` principal may read:
- Its claimed Task in full.
- One-hop related Tasks: the direct parent, direct children, direct declared dependencies, and direct dependents (Tasks that declare the claimed Task as a dependency). Dependencies remain subject to the sibling-only rule in the Task Model.

Related Tasks are returned as a limited coordination summary: identifiers, title, status, hierarchy/dependency relationships, and blocker information. Related-task access does not expose the related Task's prompt, input, expected output, external references, arbitrary metadata, claim details, Progress, Result, Summary, or Tool Calls. Visibility does not recursively expand from a related Task to its other relatives or subtree.

A claim in any state, including `finished` and `cancelled`, keeps its Task readable by the claiming Worker. The one-hop page is bounded to `200` summaries ordered by `(createdAtMs, id)`; the read reports `relatedTruncated: true` when a Task has more direct relatives than that, and never silently shortens the response.

Owner and Admin may read all Task records and their full supported coordination/execution data, including Tool Calls and Summaries. Owner and Admin global reads do not imply access to Worker-local files, environment variables, Harness Provider Credentials, or other local secrets.

## Worker and Agent Observability

Owner and Admin may read Worker status and scheduling-relevant inventory. Owner may also read internal Agent runtime state that the Worker reports for coordination. Such state is telemetry owned by the Worker, not a separate Agent identity, and grants no control over the Agent process.

Myrlet can expose only runtime information actually reported by the Worker. The current V1 Worker protocol does not define a separate Agent-state frame or introspection of Harness-private subagents/Sessions; richer Agent telemetry requires its own approved protocol contract. Worker-tier principals do not receive global Worker or Agent observability.

## Pairing and Worker Credentials

- Pairing codes are one-time, short-lived, and issued only by an authenticated Admin.
- Redeeming a valid code via `POST /v1/pair` immediately issues a Worker bearer credential bound to `(hubId, workerId)` and consumes the code. A newly paired Worker starts at `permissionTier: worker`.
- Only Admin may change the server-stored Worker permission tier to `worker` or `owner`; a Worker cannot elevate itself through pairing, inventory, or API payloads.
- Credential rotation invalidates the previous credential immediately and closes active WSS sessions while preserving the Worker's permission tier.
- Re-pairing a revoked Worker starts a fresh trust decision, resets its permission tier to `worker`, and clears both configuration snapshots; an Admin must explicitly promote it again if needed.
- Worker stores its binding atomically in `worker/credentials.json` with mode `0600` (POSIX) or equivalent owner-only ACL. Missing or corrupt credential files fail closed rather than silently generating a new identity.
- Revocation removes trust and disconnects the Worker. Token and pairing-code plaintext must never appear in Task data, logs, code, or release artifacts.

## Worker Trust and Configuration Review

Two Admin-controlled **Security & Trust** gates default on and are managed through Admin-only `GET`/`PATCH /v1/settings/security-trust`:

- `requireWorkerApproval`: a newly paired Worker is `pending` and claims nothing until an Admin approves it.
- `requireConfigurationApply`: a reported configuration that differs from the applied one blocks new work until an Admin applies it.

A settings write takes effect for subsequent decisions and leaves existing decisions in place. Pairing, approval, and configuration apply are serialized by the single SQLite writer.

| Policy | Decision point | On | Off |
| --- | --- | --- | --- |
| `requireWorkerApproval` | Successful Pair | Pending until Admin approves | Approved immediately |
| `requireConfigurationApply` | A reported configuration that differs from the applied one | New work waits until an Admin applies it | The changed report is applied in the same transaction |

Admin-only `GET`/`PATCH /v1/settings/security-trust` reads or updates one or both booleans.

- A pending Worker can connect, send heartbeats, present its configuration, and perform ordinary reads, but it **claims nothing**. Admin may approve or revoke it.
- **Two snapshots per Worker**: the Hub keeps the **Reported Config** (latest received from `worker.hello`) and the **Applied Config** (what it schedules capabilities against). Each carries `configSha256`, the SHA-256 of its canonical reviewable content.
- **Reviewable content**: `capabilities` only. Every other reported fact — `slots` and ordered Executor kinds — is inventory that takes effect immediately with no Apply. The Worker `name` and `roles` are Hub-stored attributes set by Admin through `PATCH /v1/workers/{id}`; they take effect immediately, are never sent to the Worker, and are outside the configuration review. `name` is an optional display name (at most 64 characters, not unique) and is never used for identity, authorization, or routing; readers show `workerId` when it is absent. `roles` feeds only the soft `preferredRole` match. Host observations and timestamps remain ordinary telemetry. Executor `path` / `args`, `hub`, `hubCaFile`, `shutdownTimeoutMs`, and credentials stay local and are never reported.
- **Apply by content hash**: Admin-only `POST /v1/workers/{id}/config/apply` takes `{ configSha256 }` and applies the Reported Config only if its hash equals the supplied value, so a newer, unreviewed report can never be applied by mistake. A mismatch returns `409 InvalidTransition`; the response is `{ appliedConfigSha256 }`. Applies the Worker's current Reported Config as its Applied Config, and from then on the Hub schedules against it.
- **Pending is derived**: a configuration is pending when the reported hash differs from the applied hash; `reportedConfigSha256 != appliedConfigSha256`. Nothing extra is stored. Only a `capabilities` change moves that hash and pauses new work; a `slots` or Executor-kind change on reconnect updates the reported inventory without creating a pending review or pausing scheduling. The Hub offers work and accepts a claim only when both gates pass.
- **Apply off**: with `requireConfigurationApply` off, a changed report is applied in the same transaction as it arrives; the route remains available.
- **Scheduling**: the Hub offers new work, and accepts a claim, only when the Worker is approved and its `reportedConfigSha256` equals its `appliedConfigSha256`. It reads `capabilities` from the Applied Config, `slots` and Executor kinds from the latest reported inventory, and `roles` from the Hub-stored Worker attribute.
- **Re-pairing** a revoked Worker ID clears both snapshots. An Apply binds to content, so no counter, revision, or other ordering metadata exists.
- Configuration changes arrive only by reconnect. There is no separate inventory frame or exchange, no pause-until-ack, and no revision number.
