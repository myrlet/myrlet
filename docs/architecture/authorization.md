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
- Browser Clients keep the Admin token in memory and, so a page reload does not require re-entering it, in a single `sessionStorage` entry bound to the Hub origin that accepted it, with an absolute two-hour expiry. An expired entry, an entry cached for another Hub origin, an explicit disconnect, or an HTTP `401` clears it; the token is never written to `localStorage`, cookies, URLs, or packaged Web assets. Browser Clients default to same-origin Hub hosting with a restrictive CSP.

## Permission Tiers

### Worker — execution

A `worker` principal may:
- Read a Task it claimed (`claimedWorkerId` matches its authenticated `workerId`), including that Task's execution context, latest Progress, Result, Activity, and run record.
- Read the direct related-Task summaries defined below.
- Claim eligible Tasks and report Progress, Result, Finish, and Activity for Tasks it claimed.
- Respond to cancellation for its own Tasks through the Worker protocol.

It may not list or inspect unrelated Tasks, read global events or other Workers, create or coordinate Tasks, alter Task definitions or relationships, or administer Workers and Hub configuration. **A claim grants no Task authority**: the claiming Worker executes the Task and does not decompose or manage it.

### Owner — global Task reads, coordination subject to ownership

An `owner` principal includes all Worker permissions and may:
- Read all Tasks, Task relationships, blockers, claims, executions, Progress, Results, Summaries, Activity, and run records.
- Use Task coordination operations subject to **Task ownership**: create a Root Task; manage a Task it effectively owns or whose ancestor it effectively owns (edit, cancel, coordination-finish, create children); take ownership via `POST /v1/tasks/{id}/owner`.
- Read all Worker operational status and scheduling-relevant inventory, including connectivity, health/availability, Slots, capabilities, Executor kinds, and the Worker's `name` and `roles`.
- Read the [Workspace](workspaces.md) catalog and the current [prompt/skill catalogs and bindings](context.md).
- Read internal Agent runtime state when it is reported by the Worker.

Owner is observational and coordinative with respect to Workers. It cannot enroll, approve, revoke, rotate, or otherwise administer a Worker; change Worker capabilities, name/roles, or inventory; issue or revoke credentials; change permission tiers; or modify Hub/system/security configuration.

This tier does not add a separate dispatch or Task Assignment API. Workers still claim queued Tasks under the existing Task Model; `preferredWorkerId` remains a soft preference, not an assignment or read grant.

### Admin — system administration

The Admin principal can perform all global Task reads and every Task coordination operation, and additionally:
- Enroll, approve, and revoke Workers through the supported trust operations.
- Issue, rotate, and revoke Worker credentials.
- Set a Worker's permission tier to `worker` or `owner`, and set its display `name` and `roles`, through `PATCH /v1/workers/{id}`.
- Read Worker-reported scheduling inventory; this does not write to the Worker's local `worker.yaml` or manage Harness configuration.
- Manage the [Capability list](#capability-list): add, list, and remove capabilities.
- Manage the [Workspace](workspaces.md) catalog: create, update, and safely delete logical Workspaces. `general` is protected, and a Workspace any Task references cannot be deleted.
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
- The Admin may perform every Task coordination action. Admin takeover clears `ownerWorkerId` and records `byAdmin: true` in the ownership-change event; Admin is not a synthetic Worker owner.

## Task Read Visibility

For authorization, a Task is assigned to a Worker when that Worker claims it (`claimedWorkerId`). A Task's `preferredWorkerId` is a routing preference and grants no read access.

A `worker` principal may read:
- Its claimed Task in full.
- One-hop related Tasks: the direct parent, direct children, direct declared dependencies, and direct dependents (Tasks that declare the claimed Task as a dependency). Dependencies remain subject to the sibling-only rule in the Task Model.

Related Tasks are returned as a limited coordination summary: identifiers, title, status, hierarchy/dependency relationships, and blocker information. Related-task access does not expose the related Task's prompt, input, expected output, external references, arbitrary metadata, claim details, Progress, Result, Summary, run record, or Activity. Visibility does not recursively expand from a related Task to its other relatives or subtree.

A claim in any state, including `finished` and `cancelled`, keeps its Task readable by the claiming Worker. The one-hop page is bounded to `200` summaries ordered by `(createdAtMs, id)`; the read reports `relatedTruncated: true` when a Task has more direct relatives than that, and never silently shortens the response.

Owner and Admin may read all Task records and their full supported coordination/execution data, including Activity, Summaries, and run records. Captured Activity may contain secrets; it follows the Task's read scope and is not redacted (see [Security — Non-Invasive Harness boundary](security.md#non-invasive-harness-boundary-explicitly-no-sandbox)). Owner and Admin global reads do not imply access to Worker-local files, environment variables, Harness Provider Credentials, or other local secrets.

## Worker and Agent Observability

Owner and Admin may read Worker status, scheduling-relevant inventory, and the server-assigned `permissionTier`; this tier is observational information, not a credential. Owner may also read internal Agent runtime state that the Worker reports for coordination. Such state is telemetry owned by the Worker, not a separate Agent identity, and grants no control over the Agent process.

Myrlet can expose only runtime information actually reported by the Worker. The current V1 Worker protocol does not define a separate Agent-state frame or introspection of Harness-private subagents/Sessions; richer Agent telemetry requires its own approved protocol contract. Worker-tier principals do not receive global Worker or Agent observability.

## Pairing and Worker Credentials

- Pairing codes are one-time, short-lived, and issued only by an authenticated Admin.
- The `worker pair` command reads the enrollment code from standard input, never from command arguments.
- Redeeming a valid code via `POST /v1/pair` immediately issues a Worker bearer credential bound to `(hubId, workerId)` and consumes the code. A newly paired Worker starts at `permissionTier: worker`.
- `suggestedWorkerId` on an enrollment code is only a default identity, never a binding requirement: redemption may omit `workerId` to use it, or supply any canonical `workerId` to choose another identity. Re-pairing the same Worker ID after revocation is allowed and follows the re-pairing rules below; pairing an already-enrolled, unrevoked Worker is refused.
- Only Admin may change the server-stored Worker permission tier to `worker` or `owner`; a Worker cannot elevate itself through pairing, inventory, or API payloads.
- Credential rotation invalidates the previous credential immediately and closes active WSS sessions while preserving the Worker's permission tier. Task coordination writes revalidate the original credential and current tier inside the single-writer transaction, before any mutation or idempotent reply. A queued request using a rotated or revoked credential is rejected; a demoted Worker cannot coordinate.
- Re-pairing a revoked Worker starts a fresh trust decision, resets its permission tier to `worker`, and clears its stored inventory; an Admin must explicitly promote it again if needed.
- Worker stores its binding atomically in `worker/credentials.json` with mode `0600` (POSIX) or equivalent owner-only ACL. Missing or corrupt credential files fail closed rather than silently generating a new identity.
- Revocation removes trust and disconnects the Worker. Token and pairing-code plaintext must never appear in Task data, logs, code, or release artifacts.

## Worker Trust and Approval

One Admin-controlled **Security & Trust** gate defaults on and is managed through Admin-only `GET`/`PATCH /v1/settings/security-trust`:

- `requireWorkerApproval`: a newly paired Worker is `pending` and claims nothing until an Admin approves it.

A settings write takes effect for subsequent decisions and leaves existing decisions in place. Pairing and approval are serialized by the single SQLite writer.

| Policy | Decision point | On | Off |
| --- | --- | --- | --- |
| `requireWorkerApproval` | Successful Pair | Pending until Admin approves | Approved immediately |

- A pending Worker can connect, send heartbeats, report its inventory, and perform ordinary reads, but it **claims nothing**. Admin may approve or revoke it.
- **Inventory is latest-only**: the Hub stores only the Worker's latest reported inventory from `worker.hello`. A `worker.yaml` change takes effect as soon as the Worker reconnects and reports it; the Hub schedules against that latest report. The Worker `name` and `roles` are Hub-stored attributes set by Admin through `PATCH /v1/workers/{id}` and are never sent to the Worker. `name` is an optional display name (at most 64 characters, not unique) and is never used for identity, authorization, or routing; readers show `workerId` when it is absent. An Admin can set or change `name`, but omitting it preserves the stored value and there is no way to clear it back to absent. `roles` feeds only the soft `preferredRole` match.
- **Scheduling**: the Hub offers new work, and accepts a claim, only when the Worker is approved. It reads the Worker's `capabilities`, `slots`, and Executor kinds from the latest reported inventory, and `roles` from the Hub-stored Worker attribute.
- **Re-pairing** a revoked Worker ID clears its stored inventory.
- Configuration changes arrive only by reconnect. There is no separate inventory frame or exchange, no pause-until-ack, and no revision number.

## Workspace Catalog

Logical Workspaces are Hub-managed Task grouping data, not Worker inventory or Harness state. Reads require the Owner/Admin global-read tier; every write requires the Admin principal. A `worker`-tier principal never lists the catalog. The model, routes, and delete protection are owned by [Workspaces](workspaces.md).

## Prompt and Skill Context

Prompt/skill catalogs and bindings are Hub data. Catalog and binding reads require the Owner/Admin global-read tier; every write requires Admin. A `worker`-tier principal never lists them. The claiming Worker receives only the complete snapshot captured by its own committed claim, and the Harness reads that snapshot through local commands. Catalog content, administration, and the claim snapshot are owned by [Prompt and Skill Context](context.md).

## Capability List
Capabilities are Admin-managed Hub data that name environment constraints a Worker provides and a Task may require. The Hub keeps one table `capabilities(name, description, created_at_ms)`.

- **Name**: `[a-z0-9][a-z0-9-]*`, at most 32 characters. **Description**: at most 256 characters; it states what the capability means and how an operator can verify it. Myrlet never executes a description.
- **Meaning**: a capability names an environment constraint a Harness cannot remove by itself — container or virtualization support, hardware, network reachability, access granted to the host, or a platform such as `xcode`. Software a Harness can install itself (language toolchains, packages, CLIs, versions) is not a capability.
- **Routes**: `GET /v1/capabilities` returns `[{ name, description }]` to any authenticated tier; `POST /v1/capabilities` `{ name, description }` is Admin-only and returns `409` for a duplicate; `DELETE /v1/capabilities/{name}` is Admin-only and returns `409` while any non-terminal Task's `requiredCapabilities` contains it. Each change emits one `capability.changed { name, removed }` event.
- **Task side**: Task create, update, and Bundle import reject any `requiredCapabilities` entry not in the list (`400 InvalidInput`).
- **Worker side**: `worker.yaml` `capabilities` must be chosen from the list, at most 16 per Worker. The Hub accepts a reported inventory as-is and never rejects the connection, pauses scheduling, or blocks the Worker over an unrecognized name. Worker reads (`GET /v1/workers`, `GET /v1/workers/{id}`, and Snapshot Worker entries) expose a derived `unknownCapabilities` list of reported names not in the list, computed on read and never stored. An unknown name can never match a Task because Task names must come from the list.
- Removing a capability edits no Task and no `worker.yaml`; a Worker that still reports it shows it in `unknownCapabilities`.
