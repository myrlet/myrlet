# Authorization, Worker Trust, and Security

Myrlet secures its own control plane (HTTP, SSE, WSS, and Myrlet-owned files). It does **not** sandbox Harnesses or manage Harness Provider Credentials.

This document owns authentication and permission tiers, Task ownership and read visibility, pairing and Worker trust, and the transport, filesystem, and untrusted-input boundaries that enforce them. Operational deployment procedures live in [Security operations](../guides/security.md); they do not restate these rules.

A [Space](spaces.md) is a Hub authorization boundary for Worker discovery, Task reads, claim admission, and live cross-Task collaboration. It is not a filesystem, VM, Harness Session, or Worker-affinity boundary.

## Principals and Permission Tiers

Myrlet has two principal kinds and three permission tiers. The `worker` and `owner` tiers use the **same Worker principal and credential**; `admin` is a separate system principal.

| Permission tier | Principal / credential | Authority |
| --- | --- | --- |
| `worker` | Worker principal authenticated by its Hub-issued bearer credential | Execute Tasks it claims, read its claimed Task and Tasks in Spaces where it holds a Space grant, report its own ordered lifecycle, Progress, Result, and Activity, and cooperate through Space grants. |
| `owner` | The same Worker principal and credential, with an Admin-assigned tier | All Worker permissions, global Task reads, Task coordination subject to Task ownership, and read-only observation of Worker operational and reported runtime state. |
| `admin` | Admin principal authenticated by a per-device Admin CLI credential or the Hub's single shared Web login credential (random token or chosen passphrase, exchanged at login for a browser session) | Global Task coordination plus Worker, credential, permission-tier, Hub, and system administration. |

The `owner` tier is an authorization level on a Worker identity, **not a separate Agent identity**. A Worker credential authenticates `workerId`; the Hub loads the Worker's permission tier from server-controlled state. The client cannot select or elevate its tier. A newly paired Worker defaults to `worker`; only Admin may promote or demote it to `owner`. The `admin` tier is never assigned to a Worker.

All Agents, Harnesses, and execution processes running within one Worker share that Worker's complete Myrlet authority. Agent IDs and Harness/session identifiers may be used for local correlation or reported observability, but they are not authorization principals. Myrlet does not claim to isolate Agents that share one Worker runtime and credential.

Rules:
- Hub stores only **verifiers**, never plaintext Worker tokens, Admin CLI credentials, the shared Web login credential, browser session credentials, pairing codes, or Device Authorization device codes, and compares them in constant time. High-entropy secrets — Worker tokens, Admin CLI credentials, a randomly generated Web Admin Token, pairing codes, device codes, and browser session credentials — use a SHA-256 verifier. An operator-chosen Web login passphrase is stored only as a salted, costed PBKDF2-HMAC-SHA256 verifier. The one non-secret exception is the short Device Authorization **user code**, a display identifier the approving operator matches; it is stored in plaintext so it can be listed and is never a credential.
- Authentication runs **before** request bodies are buffered or parsed (`401` on missing, invalid, or revoked credentials).
- Credentials in URL query parameters are forbidden.
- Any approved Worker credential, at either the `worker` or `owner` tier, may use Worker-bound WSS and claim an eligible `queued` Task in a Space where it holds `execute` (or `collaborate`). Lifecycle, Progress, Result, and Activity are limited to Tasks that Worker claimed, independent of later Space-grant revocation.
- Owner-tier credentials additionally authorize global Task reads and Task coordination writes subject to Task ownership, plus read-only Worker operational and reported Task runtime observability, but never Worker administration.
- A Worker with `collaborate` on a Task's Space may use live `Append`/`Close` control on that live Task in the same Space; `read` and `execute` alone cannot. Close stays graceful and never finishes the Task.
- Admin CLI credentials and the shared Web login credential authorize global reads, Task coordination, and system administration. They **cannot spoof** Worker claims, Lifecycle, Progress, Result, Activity, cancellation acknowledgements, or WSS connections; those operations must originate from the claiming Worker credential. The Admin CLI verifier is checked before the Worker verifier, so a token matching an Admin credential authenticates only as Admin and never as a Worker; Admin credentials are also rejected on Worker-only paths.
- A global SSE stream rechecks the original credential on subscription, before emitting a relevant trust change and once a minute regardless of traffic. A failed check closes the stream.
  - A Worker stream ends when the credential is revoked or rotated, its identity changes, or its tier is no longer `owner`. An Admin CLI stream ends when its credential is revoked; a Web stream ends when the shared Web login credential is rotated or cleared, because the rotation deletes every browser session. Admin streams revalidate against the Hub's current credential state on trust-change signals and the periodic fallback. Frames already written cannot be recalled.
  - This is not atomic revocation. Frames already written to the transport before the change are delivered data and cannot be recalled, and an event can be delivered up to one tick interval after a change that has not yet been observed; the guarantee covers events not yet emitted.
- Browser Clients authenticate with the Hub's single shared Web login credential — a randomly generated Web Admin Token or an operator-chosen passphrase. A native same-origin login form submits the credential once to the Hub; the Hub verifies it and, on success, sets a persistent, same-origin `HttpOnly` cookie carrying a **separate opaque random browser session credential**, never the submitted token or passphrase. The cookie is `SameSite=Strict`, `Secure` on HTTPS, and no credential or session is copied into JavaScript state, `localStorage`, `sessionStorage`, URLs, or packaged Web assets. Unsafe cookie-authenticated requests require a same-origin `Origin` check. The cookie has a 365-day browser `Max-Age`; a session has no application expiry and remains valid until the shared credential is rotated or cleared, or that browser logs out. Rotation deletes every session, so each old browser cookie is rejected. Browser Clients default to same-origin Hub hosting with a restrictive CSP.

## Permission Tiers

### Worker — execution

A `worker` principal executes and reports only on Tasks it claimed, answers cancellation for them, and reads within its Space grants. It may claim only Tasks in Spaces where it holds `execute` or `collaborate`; the shared `general` Space grants `collaborate` to every approved Worker, and every other Space requires an explicit grant (`spaces.md#worker-space-grants`). It reads its claimed Task in full, reads every Task in readable Spaces, receives limited related summaries only for direct relatives in readable Spaces, and may Append/Close another live Task in a Space where it holds `collaborate`. A Worker-tier credential still may not list unrelated global fleet data, create or edit Tasks, alter Task relationships, or administer Workers and Hub configuration. **A claim grants no Task authority**: the claiming Worker executes the Task and does not decompose or manage it. A claim keeps its own Task readable and reportable after a Space grant is revoked so revocation never strands the claim or blocks its lifecycle.

### Owner — global Task reads, coordination subject to ownership

An `owner` principal adds global Task and Worker operational reads, Task coordination subject to
**Task ownership**, the Space catalog, current scoped Prompts, and Worker runtime data the current
protocol reports; richer Agent telemetry is future work under #43. Owner is observational and
coordinative with respect to Workers: it cannot enroll, approve, revoke, rotate, administer, change
tiers or inventory, or modify Hub/system configuration. This tier adds no dispatch or Task Assignment
API; Workers still claim queued Tasks, and `preferredWorkerId` remains a soft preference. Owner/Admin
global reads remain unrestricted by Space grants; Space grants do not broaden Owner or Task-management
authority.

### Admin — system administration

The Admin principal can perform all global Task reads and ordinary Task coordination operations, subject to the [standing draft authority](#standing-draft-authority) restriction. It can also:
- Enroll, approve, and revoke Workers through the supported trust operations.
- Issue, rotate, and revoke Worker credentials.
- Set a Worker's permission tier to `worker` or `owner`, and set its display `name` and `roles`, through `PATCH /v1/workers/{id}`.
- Read Worker-reported scheduling inventory; this does not write to the Worker's local `worker.yaml` or manage Harness configuration.
- Manage the [Capability list](#capability-list): add, list, and remove capabilities.
- Manage the [Space](spaces.md) catalog: create, update, and safely delete logical Spaces. `general` is protected, and a Space any Task references cannot be deleted. Manage the [scoped Prompts](context.md#management): create or replace and delete the one Prompt of the `hub`, a Space, or a Worker scope.
- Modify Hub and system configuration, including security-related settings.

Admin remains a distinct principal and cannot impersonate a Worker for Worker-originated execution operations.

## Admin Credential Lifecycle

The Admin remains **one principal with one authority**. V1 has no Admin accounts, per-Admin roles, or custom scopes. Remote access has two credential forms — per-device Admin CLI credentials and one shared Web login credential (random token or chosen passphrase, exchanged for a browser session). Hub Local Root is a local-operating-system capability, not a third Myrlet principal or an HTTP credential.

### Hub Local Root

Hub Local Root provides first-run bootstrap and recovery without requiring an existing remote Admin or an enabled Web UI. It is an OS capability, not a stored credential.

- The Hub exposes the local-only Unix domain socket `$MYRLET_HOME/hub/admin.sock`. It is owned by the Hub service identity, has mode `0600`, is created only after `hub/hub.lock` is held, and is never exposed over TCP or HTTP. It is separate from `worker/control.sock`.
- The CLI selects this path only through the explicit `--local` flag. These commands connect to `$MYRLET_HOME/hub/admin.sock`, ignore `MYRLET_HUB_URL` and `MYRLET_ADMIN_TOKEN`, and never fall back to HTTP. The CLI must fail clearly if the socket is unavailable or the platform lacks peer-credentialed local IPC.
- The Hub verifies the peer identity using the platform's local peer-credential mechanism (for example, `SO_PEERCRED` on Linux or `getpeereid` on macOS/BSD) and accepts Local Root operations only from the OS administrator identity (UID 0 on supported Unix-like hosts). Socket mode is an additional filesystem boundary, not the authorization check.
- Local Root can run only the local-only Admin commands (`list devices`, `approve`/`deny device:…`,
  `revoke`/`revoke --all`, `create`/`rotate webtoken`, `create`/`rotate password`) with `--local`;
  exact syntax is owned by the [CLI reference](../../skills/myrlet/references/cli.md#administration).
  In a container, run the same command inside the Hub container as UID 0.
- Local Root can approve or deny any pending Admin Device Authorization request, create the initial shared Web login credential (random Web Admin Token or chosen passphrase), rotate that credential in either mode, revoke an individual Admin CLI credential, and revoke all remote Admin credentials. A newly created or rotated Web token is displayed once to the operator's terminal; a chosen passphrase is read twice from the controlling terminal with echo disabled and is never displayed. Neither the passphrase nor the token is persisted by the CLI or written to logs. All mutations go through the Hub's existing single-writer path; the CLI never writes SQLite directly.
- Local Root verifies peer UID before reading and allows three seconds each for reading and writing one line. Local Root is never stored in the Hub database and cannot be issued, rotated, disabled, or revoked through HTTP or by a remote Admin. If the Hub-local socket is unavailable, Local Root operations fail closed; there is no HTTP fallback.

### Admin CLI credentials

Each CLI installation/device receives an independent, high-entropy Admin bearer credential. All such credentials have identical Admin authority.

- `myrlet login` starts Device Authorization. The CLI displays a short-lived, one-time user code, a non-secret request ID, and a verification URL; it keeps the separate device code in process memory and polls until the request is approved, denied, or expired. The request ID lets the approving operator match the CLI to a pending request in the Web UI or local CLI.
- An existing Admin CLI credential, the Web UI authenticated with the shared Web login credential (when `uiEnabled: true`), or Hub Local Root can approve or deny a pending request. Local Root is the only approver during the bootstrap state where `admin_credentials` has no active rows and no shared Web login credential is provisioned. If Local Root has already provisioned the credential and the Web UI is enabled, that Web session can approve the first CLI device. With `uiEnabled: false`, Web approval is unavailable and Local Root or an existing Admin CLI credential must be used.
- Approval permits one-time redemption. The Hub issues a new independent Admin CLI credential and stores only its SHA-256 verifier. The device code is stored as a verifier and is never logged or accepted as an API credential; the short user code is a non-secret display identifier, stored so an approving operator can list and match it, and is likewise never accepted as a credential.
- Each issued credential has a stable credential ID so an Admin can list and revoke individual CLI devices. A remote Admin may revoke another Admin CLI credential, but cannot revoke its own credential or perform revoke-all. Local Root can revoke all remote Admin credentials.
- The CLI stores its Admin credential at `$MYRLET_HOME/credentials.json` with owner-only permissions (`0600` on POSIX); the Worker credential remains at `$MYRLET_HOME/worker/credentials.json`. The Admin record binds the token to the canonical `hubOrigin`; before attaching it to a request, the CLI checks the configured origin and fails locally on a mismatch without sending the token. The CLI tries the root-level file first and falls back to the Worker file only when the root-level file is absent or unreadable (an unsafe path — symlink, foreign owner, or group/world-accessible mode — counts as unreadable). A readable but rejected or origin-mismatched Admin credential fails closed rather than silently downgrading. This file layout does not isolate same-UID processes; a shared Hub/Worker data root remains an explicit operator-accepted risk. Never place tokens in Task data, command arguments, URLs, logs, or Harness environments.
- `myrlet logout` clears the local CLI credential. It does not revoke the server-side credential; another Admin or Local Root performs remote revocation.
- `MYRLET_ADMIN_TOKEN` remains an optional CLI-only override for non-interactive use. It represents an ordinary revocable Admin CLI credential and never grants Local Root authority. The Hub ignores it and does not require it at startup. Credential lookup order is: explicit `MYRLET_ADMIN_TOKEN`, readable `$MYRLET_HOME/credentials.json`, then `$MYRLET_HOME/worker/credentials.json` when the root-level file is absent or unreadable. A readable but Hub-rejected Admin credential fails authentication; it does not silently fall back.

Device Authorization requests are unauthenticated to create, but the Hub bounds and rate-limits them. The user code is for the approving operator; the device code is for the polling CLI. A request cannot approve itself. Requests are one-time and short-lived; approval, denial, expiry, and redemption are serialized by the Hub writer. The Hub does not expose a general account-registration, multi-user account, or password-reset flow; the shared Web login credential is provisioned only through Local Root.

### Single Web login credential

There is exactly one shared Web login credential per Hub, shared by every browser. It is either a randomly generated Web Admin Token or an operator-chosen passphrase, and it is separate from all Admin CLI credentials. Only one mode is active at a time.

- Hub Local Root creates the initial credential. `myrlet create password --local` reads a passphrase twice from a controlling terminal with echo disabled; `myrlet create webtoken --local` generates a random token. Both are initial-only and respect the existing already-provisioned guard. `myrlet rotate password --local` and `myrlet rotate webtoken [--local]` replace the credential and may switch modes. A mismatch, interrupted input, or absent terminal leaves credential state untouched. The passphrase is never accepted in a command argument, environment variable, or HTTP request, and is never printed in text or `--json` output.
- An operator-chosen passphrase is treated as a human secret. The CLI derives a random-salted PBKDF2-HMAC-SHA256 verifier (600,000 iterations; minimum 12 characters, maximum 1024 bytes) and sends only that verifier over the local Root socket. The Hub stores the encoded verifier in the single shared credential slot; neither the CLI nor the Hub persists, logs, or displays the passphrase text. Verification is costed and bounded: at most four derivations run concurrently Hub-wide, each is bounded by the request timeout; the login body is capped at 8 KiB and read before a derivation slot is taken; and the slot is owned by the blocking derivation itself, so cancelling an HTTP request cannot release capacity while PBKDF2 is still running. There is no per-source lockout, so an operator must choose a high-entropy passphrase.
- A randomly generated Web Admin Token is 32 random bytes. The Hub stores only its lowercase hex SHA-256 verifier in the same slot. The CLI displays a newly created or rotated token once to the operator's terminal and does not persist or log it.
- The login form submits the shared credential once. After successful verification the Hub issues a **separate opaque random browser session credential**, stores only its SHA-256 verifier in `web_admin_sessions`, and sets the cookie to that session. The token or passphrase itself is never placed in the cookie, JavaScript state, browser storage, a URL, a log, a persisted file, or a response body.
- The cookie is named `myrlet_admin`, scoped to `/`, and uses `Max-Age=31536000` (365 days), `HttpOnly`, `SameSite=Strict`, and `Secure` on HTTPS. This is browser persistence only: sessions have no application expiry and remain valid until the shared credential is rotated or cleared, or that browser logs out. Browsers may evict persistent cookies earlier under their own storage policies.
- Rotating or clearing the shared credential writes the new verifier and deletes every browser session in the same transaction. All existing cookies are rejected on their next request and must be replaced by logging in with the new token or passphrase. The Hub cannot erase cookies from other browsers proactively.
- Browser logout also deletes that browser's session server-side and clears its cookie with an expired `myrlet_admin` value; it does not rotate or revoke the shared credential. Deleting the session commits the existing `admin.web_token_changed` invalidation so Admin SSE streams revalidate promptly: streams authenticated by that session close, while streams of other browser sessions revalidate successfully and keep running.
- An authenticated Admin CLI credential or Local Root may rotate the shared credential; the Web session cannot invoke rotation, so the token or passphrase is never returned to frontend JavaScript.
- The Web UI can list and approve or deny pending Admin CLI Device Authorization requests and continues to manage Workers, including Worker approval and explicit Owner promotion.
- V1 intentionally has no per-browser Admin identity, device approval, or attribution. Every browser that logs in with the shared credential has the same Admin authority.

### Revocation and Worker boundary

- Every remote Admin request is authenticated against the current Hub credential state. Revoking a CLI credential or rotating/clearing the shared Web login credential rejects subsequent requests. The Hub emits a post-commit Admin credential-change event; every Admin SSE stream consumes it and revalidates its original credential before emitting another protected frame. A 60-second safety revalidation remains in place; if a stream misses or lags the invalidation signal, it is closed rather than continuing with uncertain authorization.
- Local Root revoke-all removes all remote Admin CLI credentials, clears the shared Web login credential and every browser session, and invalidates pending Device Authorization requests. It does not affect Worker credentials or the Local Root operating-system boundary.
- Worker enrollment remains separate from Admin Device Authorization: an Admin issues a one-time Worker enrollment code; `myrlet pair` reads it from standard input and receives a Worker credential. A newly paired Worker defaults to `permissionTier: worker` and, with the default trust policy, remains pending until explicitly approved.
- Worker approval and Owner promotion remain separate Admin actions. Only Admin can promote a Worker to `owner`; pairing never grants Owner.
- The Worker does not inject Admin credentials, the shared Web login credential or its browser session, or Local Root authority into Harness environments. Harnesses act under their Worker's identity and use the Worker-local CLI/control socket; they never run Admin Device Authorization. This is a non-injection guarantee, not filesystem isolation: a Harness running under the same OS identity can read any file that identity can read, including `$MYRLET_HOME/credentials.json`. The shared-`MYRLET_HOME` deployment is an explicit operator opt-in, never an isolation boundary.

## Task Ownership

Ownership is a coordination boundary between Workers; per-Agent identity stays out of scope.

- The owner of a Task is the Worker recorded in its stored `ownerWorkerId`. All Agents on that Worker share it.
- A Task submitted with a Worker credential is owned by that Worker; a Task submitted by the Admin has no owner.
- **Authority inherits down the tree**: A Worker W may manage Task T iff W is the effective owner of T or of any ancestor of T. Managing covers creating a child under T, editing T, cancelling T, manually triggering T's draft, and [live Task control (Append and Close)](worker-protocol.md#live-harness-control). A Worker with `collaborate` on T's Space may also perform live Append/Close on T without owning it; Close stays graceful and does not Finish the Task. A Bundle imported under an existing parent requires authority on that parent; imported Tasks are owned by the importer. Draft creation, edit, cancellation, and manual trigger use exactly this authority; a Worker-tier credential without owner authority is refused, and another Owner's draft is never editable or triggerable. Close uses existing Owner/Admin Task write authority or a `collaborate` Space grant; no execution-local self-close command is introduced. An owner-tier Harness using its Worker's ordinary credential retains that principal's existing authority; this is not a new isolation boundary.
- Any owner-tier Worker may create a Root Task of either kind. Coordination groups inherit the same subtree authority and cannot be claimed, cancelled or finished by command. **Takeover**: any owner-tier Worker may become owner of a Task via `POST /v1/tasks/{id}/owner`. Takeover is unconditional by design: ownership is a coordination boundary that prevents accidental cross-Worker writes, not an isolation boundary against another owner-tier Worker. Takeover invalidates the current Task. No ownership history is stored.
- **Stored vs effective owner**: `ownerWorkerId` is the stored owner and may point at a revoked or demoted Worker. Authority comes only from an effective owner: the stored owner while it is unrevoked and owner-tier. A revoked or demoted owner keeps the record but loses its write authority; another owner-tier Worker takes over, or the Admin acts.
- **Denial**: an owner-tier Worker without authority on the Task receives `403 NotTaskOwner` with no tier fields; `requiredTier` / `currentTier` remain for tier denials only.
- The Admin may perform every manual Task coordination action. Admin takeover clears `ownerWorkerId` and signals the change; Admin is not a synthetic Worker owner.

### Standing draft authority

Only the draft's direct effective owner may arm or retime a schedule. Admin and ancestor owners keep ordinary manual authority, including disarm. An ownerless draft requires Owner takeover before arming. Takeover, revocation, demotion or a definition edit by another principal clears the grant atomically. Promotion does not restore it. Being offline does not revoke ownership. The Hub verifies the direct owner's current authority in the release transaction without replaying a credential or acting as Admin.

## Task input authorization

Durable Task inputs are authorized with the existing Task boundaries: submission accepts the same live-control Task authority (Admin, the Task's effective owner or ancestor, or a Worker holding `collaborate` on the Task's Space). A Worker-supplied `sourceTaskId` must name a Task the authenticated Worker actively claims with a live execution status; the Hub derives `sourceRoundNumber` from that source Task's open Round and rejects a spoofed Task. Reading a Task's inputs follows full Task read visibility (Owner/Admin any Task; a Worker its claimed Task or a Space with `read`). Explicit resolution of an uncertain batch requires Task write authority (the effective owner or Admin), never `collaborate` alone. The Admin Inbox remains notification-only under the separate [Inbox authority](#inbox-authority); Task inputs are not Inbox messages and give no Inbox access.

## Inbox authority

A Worker credential supplies the immutable sender Worker ID. Only that sender may create, append or replace content and read its own eligible messages. Ordinary Workers require a Task they claimed. Owner-tier senders may omit the reference or name any fully readable Task. Check current identity, tier and Task visibility on every read and write, including replay. Hide inaccessible records as missing. A message gives no Task access. Admin alone reads the entire Inbox, receives its invalidations and manages the single shared read marker. Admin cannot send or change message content. These are ordinary authenticated client operations, independent of execution reports.

## Task Read Visibility

For authorization, a Task is assigned to a Worker when that Worker claims it (`claimedWorkerId`). A Task's `preferredWorkerId` is a routing preference and grants no read access.

A `worker` principal may read:
- Its claimed Task in full, in any claim state including `finished` and `cancelled`. This survives revocation of a Space grant so the claim's lifecycle is never stranded.
- Every Task in a Space where it holds `read`, `execute`, or `collaborate`, in full, including Rounds, Activity, Result, Artifacts, the raw archive, and related summaries. `general` grants this to every approved Worker.
- One-hop related-Task summaries attached to a full read, but only for direct relatives whose own Space the Worker may read. The direct parent, children, dependencies, and dependents do not widen the Space boundary: an edge to a Task in an unreadable Space is omitted.

Related Tasks attached to a full read are returned as limited coordination summaries: identifiers, title, `kind` and status, hierarchy/dependency relationships, and blocker information. Related-task access never exposes the related Task's prompt, input, expected output, external references, arbitrary metadata, claim details, Round data or outputs, Progress, Deliverable, run record, Activity, or raw archive. A related summary never expands recursively.

Space read access covers the full read, so Round reads, Activity, Result, Deliverables, and Artifacts use the same boundary. A Task outside the Worker's read boundary — including through a dependency, parent, child, related-Task, or Task-ID edge — is concealed as `404`. A claim in any state keeps its own Task readable by the claiming Worker. The healthy related page is bounded to `200` summaries ordered by `(createdAtMs, id)`; the read reports `relatedTruncated: true` when a full read has more direct relatives than that and never silently shortens the response.

Deliverable mutation is an execution report, not a Task coordination write: only the Worker whose authenticated `workerId` matches the Task's `claimedWorkerId` may add or remove Artifacts and Links. Task ownership and Space grants do not grant this write authority, and neither an Owner nor Admin can impersonate the claiming Worker. There is no separate Owner/Admin Deliverable mutation endpoint in V1. The claiming Worker may complete pending Deliverable writes after the Task reaches `finished` or `cancelled`; these writes never reopen the Task or change its status.

Owner and Admin may read all Task records and their full supported coordination/execution data, including Rounds with their Progress and Results, the complete Deliverable (Result, Artifact metadata, and Links), Activity, run facts, and the raw Task archive. This global read is not restricted by Space grants. Captured output may contain secrets; it follows the Task's read scope and is not redacted (see [Non-Invasive Harness Boundary](#non-invasive-harness-boundary-explicitly-no-sandbox)). Owner and Admin global reads do not imply access to Worker-local files, environment variables, Harness Provider Credentials, or other local secrets.

## Worker and Agent Observability

Owner and Admin may read Worker status, scheduling inventory, the latest accepted resource-metric
sample with its freshness, bounded metric history, and the server-assigned `permissionTier`
(observational information, not a credential). Metric reads are served from Hub storage and never
contact the Worker. The current protocol defines no separate Agent or Session runtime-state frame or
read field, so no such observations are exposed; richer Agent telemetry requires its own approved
contract and would remain Worker-owned telemetry granting no control over the Agent process. Harness
Sessions stay Harness-private and are never read or restored across Tasks by Myrlet. Worker-tier
principals do not receive global Worker or Task runtime observability.

## Pairing and Worker Credentials

- Pairing codes are one-time, short-lived, and issued only by an authenticated Admin.
- The `myrlet pair` command reads the enrollment code from standard input, never from command arguments.
- Redeeming a valid code via `POST /v1/worker/pair` immediately issues a Worker bearer credential bound to its `workerId` and consumes the code. A newly paired Worker starts at `permissionTier: worker`.
- `suggestedWorkerId` on an enrollment code is only a default identity, never a binding requirement: redemption may omit `workerId` to use it, or supply any canonical `workerId` to choose another identity. Re-pairing the same Worker ID after revocation is allowed and follows the re-pairing rules below; pairing an already-enrolled, unrevoked Worker is refused.
- Only Admin may change the server-stored Worker permission tier to `worker` or `owner`; a Worker cannot elevate itself through pairing, inventory, or API payloads.
- Credential rotation invalidates the previous credential immediately and closes active WSS sessions while preserving the Worker's permission tier. Task coordination writes revalidate the original credential and current tier inside the single-writer transaction, before any mutation or idempotent reply. A queued request using a rotated or revoked credential is rejected; a demoted Worker cannot coordinate.
- Re-pairing a revoked Worker starts a fresh trust decision, resets its permission tier to `worker`, clears its stored inventory and explicit Space grants; an Admin must explicitly promote it again and re-grant Space access if needed.
- Worker stores `{ hubOrigin, credentials: { workerId, credential } }` atomically in `worker/credentials.json` with mode `0600` (POSIX) or equivalent owner-only ACL. Pairing binds the canonical HTTP(S) origin of the contacted Hub. Import uses the local configuration or the CLI Hub URL if unconfigured. CLI and daemon reject missing, corrupt or mismatched bindings before sending. Child processes inherit the native environment with `MYRLET_ADMIN_TOKEN` removed.
- Revocation removes trust and disconnects the Worker. Token and pairing-code plaintext must never appear in Task data, logs, code, or release artifacts.

## Worker Trust and Approval

One Admin-controlled **Security & Trust** gate defaults on and is managed through Admin-only `GET`/`PATCH /v1/settings/security-trust`:

- `requireWorkerApproval`: a newly paired Worker is `pending` and claims nothing until an Admin approves it.

A settings write takes effect for subsequent decisions and leaves existing decisions in place. Pairing and approval are serialized by the single SQLite writer.

| Policy | Decision point | On | Off |
| --- | --- | --- | --- |
| `requireWorkerApproval` | Successful Pair | Pending until Admin approves | Approved immediately |

- A pending Worker can connect, send heartbeats, report its inventory, and perform ordinary reads, but it **claims nothing**. Admin may approve or revoke it.
- **Inventory is latest-only**: the Hub stores only the Worker's latest reported inventory from `worker.hello`. A `worker.yaml` change takes effect when the operator restarts the Worker and it reports the startup inventory; the Hub schedules against that latest report. The Worker `name` and `roles` are Hub-stored attributes set by Admin through `PATCH /v1/workers/{id}` and are never sent to the Worker. `name` is an optional display name (at most 64 characters, not unique) and is never used for identity, authorization, or routing; readers show `workerId` when it is absent. An Admin can set or change `name`, but omitting it preserves the stored value and there is no way to clear it back to absent. `roles` feeds only the soft `preferredRole` match.
- **Scheduling**: the Hub offers new work, and accepts a claim, only when the Worker is approved. It reads the Worker's `capabilities`, `slots`, and Executor kinds (with each Executor's advisory model list, never used for routing) from the latest reported inventory, and `roles` from the Hub-stored Worker attribute.
- **Re-pairing** a revoked Worker ID clears its stored inventory.
- Configuration changes arrive only by reconnect. There is no separate inventory frame or exchange, no pause-until-ack, and no revision number.

## Space Catalog

Logical Spaces are Hub-managed Task grouping data and a Hub authorization boundary. An Owner/Admin global reader sees the whole catalog and explicit grants; an Admin manages catalog entries and per-Worker grants. A Worker credential discovers only Spaces where it holds a grant (`general` for an approved Worker) and receives `404` for other Spaces. A pending Worker has no implicit `general` access. The model, grant levels, routes, and delete protection are owned by [Spaces](spaces.md).

## Scoped Prompt

At most one optional Markdown Prompt exists per Hub, Space, or Worker scope. Reads require the
Owner/Admin global-read tier; every write requires Admin; a `worker`-tier principal never lists or
writes Prompts. The claiming Worker receives only the snapshot captured by its own committed claim.
Content, management, and claim snapshots are owned by [Scoped Prompts and Context](context.md).

## Capability List
Capabilities are Admin-managed Hub data that name environment constraints a Worker provides and a Task may require. The list is stored in the `capabilities` table owned by [Storage](storage.md#tables).

- **Name**: `[a-z0-9][a-z0-9-]*`, at most 32 characters. **Description**: at most 256 characters; it states what the capability means and how an operator can verify it. Myrlet never executes a description.
- **Meaning**: a capability names an environment constraint a Harness cannot remove by itself — container or virtualization support, hardware, network reachability, access granted to the host, or a platform such as `xcode`. Software a Harness can install itself (language toolchains, packages, CLIs, versions) is not a capability.
- **Routes**: `GET /v1/capabilities` returns `[{ name, description }]` to any authenticated tier; `POST /v1/capabilities` `{ name, description }` is Admin-only and returns `409` for a duplicate; `DELETE /v1/capabilities/{name}` is Admin-only and returns `409` while any non-terminal Task's `requiredCapabilities` contains it. Each change emits one `capability.changed { name, removed }` event.
- **Task side**: Task create, update, and Bundle import reject any `requiredCapabilities` entry not in the list (`400 InvalidInput`).
- **Worker side**: `worker.yaml` `capabilities` must be chosen from the list, at most 16 per Worker. The Hub accepts a reported inventory as-is and never rejects the connection, pauses scheduling, or blocks the Worker over an unrecognized name. Worker reads (`GET /v1/workers`, `GET /v1/workers/{id}`, and Snapshot Worker entries) expose a derived `unknownCapabilities` list of reported names not in the list, computed on read and never stored. An unknown name can never match a Task because Task names must come from the list.
- Removing a capability edits no Task and no `worker.yaml`; a Worker that still reports it shows it in `unknownCapabilities`.

## Transport and Filesystem Safety

- **Mandatory TLS verification**: `wss://` connections always verify the Hub TLS certificate chain and hostname against Mozilla roots, plus any extra trust anchors in the operator-supplied `hubCaFile` bundle. No option disables verification. Plaintext `ws://` / `http://` is permitted under operator-controlled deployment policy. Workers warn before non-loopback plaintext connections, which transmit credentials without encryption; operators should use verified TLS across untrusted networks.
- **Current connection and monotonic stamps**: The Hub tracks one in-memory current WSS connection per Worker and drops frames from a superseded connection. Worker Progress and Result writes carry monotonic `observedAtMs` stamps, and the Hub rejects a value that moves backwards, so a delayed write can never undo a newer committed value; Round Progress is bound to its `roundNumber` so late telemetry is never reattributed; lifecycle reports carry a per-claim monotonic `seq` and digest and a stale, gapped, or conflicting report enters no state; Activity rows are keyed by `seq`; Artifact uploads are keyed by Task and Artifact ID and published only after the Hub verifies the whole object's length and SHA-256. The connection token required on every Worker HTTP write, and its stale-write rejection, are owned by [Worker protocol — Current connection](worker-protocol.md#current-connection).
- **Single-instance locks**: `MYRLET_HOME/hub/hub.lock` and `MYRLET_HOME/worker/worker.lock` are exclusive, non-blocking OS locks held for the process lifetime and released by the kernel on any exit, so a second process on the same `MYRLET_HOME` fails closed instead of sharing or corrupting state. See [Storage — Single-instance locks](storage.md#single-instance-locks).
- **Path safety**: Hub and Worker reject `MYRLET_HOME` inside a Git repository, `..` traversal, symlinked databases/credentials/locks/control sockets/state directories, `worker.yaml`, per-Task directories, Hub Artifact directories/files, and Worker Artifact staging directories/files, and group/world-accessible (`>0700` dir / `>0600` file) managed paths. The Hub-local `hub/admin.sock` is unlinked/recreated only after `hub.lock` is held and is removed on clean shutdown. Myrlet fails closed instead of silently `chmod`-ing operator files. The operator-supplied root itself may be a shared or sticky directory; only its type, symlink status, and location are checked, never its owner or mode, while ownership and private modes are enforced on every Myrlet-managed path created beneath it. The canonical layout lives in [Storage](storage.md).

## Non-Invasive Harness Boundary (Explicitly No Sandbox)

- Myrlet provides **no** filesystem, network, process, device, resource, Session, or Workspace isolation for Harnesses. A Harness runs with the OS permissions of the Worker process/container chosen by the operator.
- **Mandatory VM or container isolation**: Myrlet launches Harnesses in a single unrestricted mode (`--dangerously-skip-permissions` / `--dangerously-bypass-approvals-and-sandbox`; see [Harness integration — Launch and isolation](harness-integration.md#launch-and-isolation)). A Harness can therefore reach everything the Worker user can, so **a Worker MUST run in an isolated VM or container**. The isolation is external to Myrlet, never provided by it.
- **Shared-data-root startup guard**: A Worker whose own `MYRLET_HOME` also carries a local Hub footprint refuses to start unless the operator sets `MYRLET_WORKER_EXECUTION_BOUNDARY=shared`. The footprint is the presence of any canonical Hub-owned path under that root: `hub/hub.sqlite`, `hub/hub.yaml`, `hub/hub.lock`, or `hub/artifacts/`. An unset or empty value fails closed on a detected footprint; a value other than exactly `shared` is a configuration error, and an unreadable marker path is never read as "no Hub". `shared` only records explicit risk acceptance and adds no isolation, and a standalone Worker that sets it is unaffected: only a present footprint can make the boundary shared, so a standalone root prints no warning. The guard runs before the Worker holds any Worker state or connects, and again inside each WSS session after `hub.welcome` and before the connection token is published, so a Hub created under the same root after startup still refuses the session; that rejection is fatal rather than a retried network failure, and the warning prints at most once per process. The guard deliberately does not detect a Hub on the same physical host under a different data root, and it proves a footprint, not that a Hub is running. Its location and message are owned here; the operational procedure is in [Security operations](../guides/security.md#keep-hub-and-workers-on-separate-data-roots).
- Harness Provider Credentials (LLM API keys, CLI logins) are 100% Harness/operator-owned. Myrlet never stores, injects, rotates, or inspects them.
- **Accepted risk**: When a Harness invokes the `myrlet` CLI on the same OS account, it operates under whatever files that account can read. Owner-only permissions protect `$MYRLET_HOME/credentials.json` from other OS identities, not from same-UID processes. Do not run remote `myrlet login` under a Worker/Harness identity or place an operator's Admin CLI credential in a shared Hub/Worker runtime root. In the co-located deployment, the Worker guard and explicit `MYRLET_WORKER_EXECUTION_BOUNDARY=shared` risk acceptance are described in [Security operations](../guides/security.md#keep-hub-and-workers-on-separate-data-roots); `shared` is not a sandbox. Never set `MYRLET_ADMIN_TOKEN` on a Worker service. The shared Web login credential is never provisioned to a Worker; only its browser session is held by a browser. Ownership is a coordination boundary between Workers, not isolation between Agents on one Worker.
- **Round Progress and Result, the Task Result, Activity, the run facts, and the raw Task archive are untrusted output**: Myrlet bounds payload sizes and validates the documented shapes, but does not guarantee secret redaction. Captured tool inputs, outputs, Round Result text, Task Result Markdown, Link metadata, Artifact metadata, and every unparsed stdout line may contain secrets. They follow the Task's full read scope and are not redacted. The raw archive and Artifact bytes are never exposed in Snapshot or related-Task reads.
- **Result and Artifacts are untrusted files/content**: Hub stores the Task Result and each Round Result as bounded opaque Markdown/text. The Web UI renders Result with raw HTML disabled and no remote image loading, and only `http(s)`/`mailto` links are clickable. The Worker reads `result.md` through a no-symlink, owner-only (`0600` file, `0700` directory) open and never modifies it. Artifact bytes are never inspected, executed, or rendered inline; downloads use `application/octet-stream` and `Content-Disposition: attachment`. Artifact IDs and filesystem paths are not authorization capabilities.
- **Worker credential versus Harness access**: The Worker daemon holds the Hub-issued Worker credential at `worker/credentials.json` and uses it for every WSS session and HTTP write. The execution-local commands (`context`, `progress`, `result`, `attach`/`detach`, `link`/`unlink`, `done`) take no Hub credential: they write one JSON request to `worker/control.sock`, and the Worker performs any Hub authentication. A Harness that runs an ordinary Hub command itself (for example `myrlet list`) is authenticated as the Worker principal at the Worker's tier, because the CLI reads the same credential file. Myrlet never injects a credential into the Harness environment or hands one to the Harness process, but it does not prevent a same-OS-identity Harness from reading the Worker credential file. This is a non-injection boundary, not filesystem isolation.
- **Secrets handling**: The Hub stores only Worker, Admin CLI, Web login (random-token SHA-256 or passphrase PBKDF2), browser-session, pairing-code, and Device Authorization code verifiers, never their plaintext values. Keep Admin CLI credentials in a trusted operator account. Never place tokens, passphrases, pairing codes, or Provider Credentials in Task prompts, data, logs, or command arguments.
