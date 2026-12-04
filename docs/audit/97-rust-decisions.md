# H1 Rust decisions for audit #97

- Baseline: `88d102415b9a175e47c77779b582451a14dba380` (`main`).
- Scope: Rust-side findings plus review items `A1`, `A2`, `A3`, and `M1`. This
  branch is documentation-only; no implementation code is changed.
- Status vocabulary used below:
  - **decision-pending** - the behavior is verified and a concrete choice is
    recommended, but a maintainer or Architecture Change Issue must approve it.
  - **deferred** - implementation or a later refactor is intentionally postponed;
    nothing changes in this task.
  - **resolved** - the baseline already satisfies the finding, or this record
    accepts the current behavior as-is with evidence.

## Disposition summary

| ID | #97 status | Short outcome |
| --- | --- | --- |
| PROTO-07 | decision-pending | Seven validated limits are still absent from the fixed-constant table. The dangling Result reference is already gone. |
| STORE-10 | decision-pending | Schema/document column names still differ; correct the storage contract, no code change. |
| STORE-Q3 | decision-pending | Admin takeover clears the owner; document it. |
| STORE-Q4 | decision-pending | Missing parent returns `403` for Workers because authority is checked first; choose and document `403`, `404`, or `400`. |
| STORE-Q5 | decision-pending | A `clientRef` can shadow a stored Task ID; choose and document the collision rule. |
| STORE-Q6 | resolved | Accepted same-user TOCTOU risk; pre-existing symlinks are already rejected and the parent is `0700`. |
| STORE-Q7 | decision-pending | A cursor past the head yields an empty page and then stalls; define the contract. |
| WAPP-13 | decision-pending | Pairing code is still in argv, contrary to `security.md`; recommended fix is stdin. |
| WAPP-Q1 | resolved | Accepted operator outcome: warning plus retained Slot when durable identity is missing. |
| WAPP-Q2 | decision-pending | Hub/Worker mismatch is logged and retried forever; decide whether it must terminate. |
| WAPP-Q3 | decision-pending | Plaintext Hub URLs are accepted for any host; decide warn vs reject and align `security.md`. |
| WCORE-01 / M1 | decision-pending | Child-wide `umask(077)` is still present; needs the approved per-task Progress contract. |
| WCORE-05 | resolved | Accepted uncertainty: diagnostics, occupied Slot, no invented Finish or cancel answer. |
| WCORE-Q1 | resolved | Accepted limitation: descendants that outlive a reaped leader can only yield `Uncertain`. |
| WCORE-Q2 | resolved | Accepted V1 scope: only the owned process group is observed; no sandbox. |
| WCORE-Q6 | resolved | Accepted V1 risk: an async read can wait behind an fsync-holding writer. |
| X-05 | decision-pending | Harness process still does not receive the Worker's Hub URL or CA. |
| X-06 | decision-pending | Replay prose still overstates terminal-Task behavior. |
| CLI-03 | decision-pending | Non-admin commands still prefer the Admin token; needs the Q3 precedence decision. |
| ST-Q1 | resolved | `begin_drain` is reachable in production through `SIGUSR1`; documented and tested. |
| ST-Q4 | resolved | Cross-binary tests already live in `apps/hub/tests/e2e_resilience`; CI builds all bins first. |
| SL-Qa | decision-pending | Unknown query parameters are silently ignored; define the contract. |
| SL-Qb | deferred | Keep the hand-rolled cursor parser until that handler is next touched. |
| A1 | decision-pending | Measurement plan required; no conclusion is recorded here. |
| A2 | decision-pending | Pre-release database upgrade policy for the obsolete Slot index is not documented. |
| A3 | deferred | Queued coordination writes do not revalidate the credential presented at authentication. |
| M1 | decision-pending | Same resolution as WCORE-01. |

## Protocol and storage contract

### PROTO-07 - Documented protocol constants are missing

**Baseline evidence.**
- The seven validated limits exist in code: title 256, prompt 64 KiB, 64 tags of
  64 chars, 64 dependencies, 32 external references, and 32 required
  capabilities in `crates/protocol/src/task.rs:15-21`; 16 roles of 64 chars in
  `crates/protocol/src/trust.rs:13-16`.
- `docs/architecture/configuration.md:51-82` does not list any of those seven
  limits. It does list Worker prompt, progress size, Result size, and other fixed
  bounds.
- The cited dangling reference is no longer present: `docs/architecture/hub-api.md:223`
  points at `configuration.md#fixed-constants`, and `configuration.md:81` defines
  `Result text size | 64 KiB`. That part is **closed by evidence**.
- Worker display name is already covered by `authorization.md:126` (64 chars);
  capability description by `authorization.md:138` (256 chars); Executor kinds by
  `configuration.md:19` and `worker-protocol.md:54`.

**Options.**
1. Add the seven missing rows to `configuration.md` and keep the existing code
   limits unchanged.
2. Drop the limits that are not contractually useful and remove their validation
   code in a separate implementation change.
3. Leave the contract incomplete and treat the code constants as internal-only.

**Recommendation.** Option 1. The limits are already enforced and are observable
through validation errors; documenting them is the smallest contract fix. Do not
change code until the Architecture Change Issue is approved.

**Impact.** Documentation only. Clients gain a normative source for validation
limits and error expectations.

**Approval.** Maintainer + Architecture Change Issue (`docs/architecture/` is the
normative V1 contract).

**#97 status: decision-pending.** Disposition: deferred documentation change.

### STORE-10 - Storage column names diverge from the documented schema

**Baseline evidence.**
- `crates/store/src/schema.rs:46-82` defines `executor_kind` (claim),
  `result_observed_at_ms` (line 66), and the run record as `run_executor_kind`,
  `run_model`, `run_session_id`, `run_started_at_ms`, and `run_ended_at_ms`
  (lines 69-73).
- `crates/store/src/schema.rs:111-123` defines `workers.created_at_ms` and
  `workers.rotated_at_ms`.
- `docs/architecture/storage.md:52` names the run record `executor_kind`, `model`,
  `session_id`, `started_at_ms`, and `ended_at_ms`, and omits
  `result_observed_at_ms`. `storage.md:56` omits the Worker credential
  timestamps. The document lists both the claim `executorKind` and the run
  `executor_kind` without distinguishing the second as `run_executor_kind`.
- There is no duplicate physical column: the schema has one claim column and one
  differently named run column. The problem is contract naming, not duplication.

**Options.**
1. Update `storage.md` to the schema names: `run_*` for the run record, add
   `result_observed_at_ms`, and add `workers.created_at_ms` /
   `workers.rotated_at_ms`.
2. Rename the schema columns to the prose names with a migration.
3. Keep the prose and declare the schema internal/undocumented.

**Recommendation.** Option 1. V1 is pre-release and the schema is already in use;
renaming columns creates avoidable migration work. This is a contract text update
only and needs an Architecture Change Issue.

**Impact.** Documentation only; no data or code changes.

**Approval.** Architecture Change Issue + Store maintainer.

**#97 status: decision-pending.** Disposition: deferred documentation change.

### STORE-Q3 - Admin takeover semantics are undocumented

**Baseline evidence.**
- `crates/store/src/commands/ownership.rs:35-44` authorizes with
  `require_coordinator`, then writes `owner_worker_id = ?` using
  `caller.map(WorkerId::as_str)`. `caller` is `None` for the Admin principal, so
  an Admin takeover sets `owner_worker_id` to `NULL`; the event carries
  `by_admin: caller.is_none()` (lines 46-56).
- `docs/architecture/authorization.md:78` describes takeover only for
  owner-tier Workers. `authorization.md:81` says Admin may perform every
  coordination action but does not state that takeover clears the owner.

**Options.**
1. Document the current behavior: Admin takeover clears `ownerWorkerId` and emits
   `task.owner_changed` with `byAdmin: true`.
2. Forbid Admin takeover and require an owner-tier Worker.
3. Give Admin a synthetic owner identity.

**Recommendation.** Option 1. It matches the implemented single-owner model and
the existing `byAdmin` field. Option 3 would add a new identity concept.

**Impact.** Documentation only; behavior stays unchanged.

**Approval.** Architecture Change Issue or authorization owner.

**#97 status: decision-pending.** Disposition: deferred documentation change.

### STORE-Q4 - Missing parent returns 403 instead of 404 for Workers

**Baseline evidence.**
- `crates/store/src/commands/editing.rs:52-56` calls
  `require_authority(&tx, parent_id, owner_worker_id)` before `load_task`.
  `crates/store/src/tasks.rs:285-298` checks the coordinator tier and effective
  ownership before checking existence.
- `crates/store/src/bundle.rs:104-107` has the same order for an imported Task
  under an existing parent.
- Missing dependencies are loaded directly and become `404 NotFound`; missing
  `sourceTaskId` is mapped to `400 InvalidInput`
  (`crates/store/src/tasks.rs:243-253`). The result is inconsistent:
  missing parent -> `403 NotTaskOwner` for Workers, missing dependency -> `404`,
  Admin missing parent -> `404`.
- `docs/architecture/hub-api.md:22` and `:38` define when `403` and `404` are
  used but do not define the missing-parent case.

**Options.**
1. Keep the current order and document `403 NotTaskOwner` for a Worker targeting
   a missing parent; Admin keeps `404`.
2. Load the parent before `require_authority`, returning `404` consistently for
   missing parents.
3. Treat a missing parent as malformed input and return `400 InvalidInput`.

**Recommendation.** Option 2. It matches the dependency behavior and gives the
client an actionable error. The non-disclosure concern is limited because Task
reads already use `404` for outside-visibility Tasks; an existing parent the
Worker does not own still returns `403`. This requires a code change and contract
text, so it is not made here.

**Impact.** A Worker creating or importing under a missing parent would receive
`404 NotFound` instead of `403 NotTaskOwner`. Existing authorization checks remain
for existing parents.

**Approval.** Hub API owner + Store owner; hub-api contract text update through
the normal Architecture Change path.

**#97 status: decision-pending.** Disposition: deferred behavior + contract change.

### STORE-Q5 - A clientRef can shadow an existing Task ID

**Baseline evidence.**
- `crates/store/src/bundle.rs:52-67` builds `ref_to_id` from every non-null
  `clientRef`, then resolves any reference by map lookup and falls back to the
  literal reference. A `clientRef` equal to a stored Task ID therefore wins over
  that Task ID.
- `crates/protocol/src/bundle.rs:39-54` rejects empty and duplicate `clientRef`
  values but does not reserve the Hub Task ID namespace.
- `docs/architecture/task-model.md:86` describes local `clientRef` resolution
  but defines no collision rule.

**Options.**
1. Document that `clientRef` takes precedence over a stored Task ID (current
   behavior).
2. Reject a `clientRef` that is shaped like a Hub Task ID (for example, a
   reserved `task_` form) in `TaskBundleImportRequest::validate`.
3. Query stored Task IDs and reject only an exact existing-ID collision.

**Recommendation.** Option 2. It avoids ambiguity without a database lookup and
keeps bundle semantics local. The validation should be added with a regression
test that an ambiguous import is rejected before any Task is created. Option 3 is
more permissive but still allows the same name to become ambiguous later.

**Impact.** Some currently accepted bundle-local names would be rejected. V1 is
pre-release, so this is a safe tightening; existing unambiguous imports are
unchanged.

**Approval.** Protocol/Store maintainers; document the rule in `task-model.md`.

**#97 status: decision-pending.** Disposition: deferred validation + contract change.

### STORE-Q6 - Store open follows symlinks during sidecar checks

**Baseline evidence.**
- `crates/store/src/lib.rs:75-85` verifies the parent with `ensure_private_dir`,
  calls `verify_sqlite_sidecars(db_path)`, then calls `Connection::open(db_path)`.
- `crates/protocol/src/paths.rs:224-230` checks the database and `-wal`/`-shm`
  sidecars through `verify_private_file`; `paths.rs:246-250` uses
  `symlink_metadata` and rejects an existing symlink.
- The residual issue is a same-user TOCTOU: a symlink created after the check and
  before SQLite opens the path would be followed by SQLite. The parent is
  `0700`, so no other user can create it.
- `docs/architecture/security.md:12` states the managed-path symlink policy; the
  same-user race is outside the threat model.

**Options.**
1. Accept the same-user race and record the threat-model note (current
   recommendation).
2. Reuse an `open_private`-style descriptor for the database; SQLite still opens
   its sidecars itself, so this would not fully remove the race.
3. Add platform-specific directory-FD/openat handling or a private runtime
   directory with stronger ownership controls.

**Recommendation.** Option 1. Pre-existing symlinks already fail closed; the
remaining window requires the same OS user, which can already modify the database
directly. If R5's `open_private` is adopted for other files, it need not be applied
here because SQLite owns the actual database open.

**Impact.** None; no further code change.

**Approval.** Security/threat-model owner.

**#97 status: resolved.** Disposition: accepted as-is; this paragraph is the
threat-model note.

### STORE-Q7 - Events cursor past the head returns an empty page

**Baseline evidence.**
- `crates/store/src/events.rs:58-73` only rejects a cursor older than retention.
  A cursor greater than `latest_seq` produces an empty query result, not an
  error.
- `apps/hub/src/http/events/mod.rs:256-274` accepts any `u64` from
  `Last-Event-ID` or `?cursor=`.
- `docs/architecture/hub-api.md:302` defines the retention failure (`410
  CursorExpired`) but not a cursor ahead of the head.

**Options.**
1. Document that a cursor past the head is an empty page and define how the
   stream resumes.
2. Reject a cursor greater than the current head with `400 BadRequest`.
3. Clamp such a cursor to the head.

**Recommendation.** Option 2 is the safest contract: a future cursor is malformed
for this Hub and can otherwise silently stall a subscriber until the sequence
passes the bogus value. Document the chosen code and implement it in the events
handler if approved. Option 1 is acceptable only if the empty-page behavior is
explicitly specified; the current code already behaves that way, but the prose
does not.

**Impact.** Choosing `400` changes the response for a malformed cursor; choosing
documentation-only preserves behavior but needs a clear stream-resume rule.

**Approval.** Hub API owner + Architecture Change Issue.

**#97 status: decision-pending.** Disposition: deferred contract + possible code change.

## Worker application and process behavior

### WAPP-13 - Pairing code exposed in argv

**Baseline evidence.**
- `apps/worker/src/main.rs:91-92` requires `--code` and reads its value from the
  argument vector.
- `docs/architecture/security.md:22` says pairing codes must never appear in
  command arguments.
- The documented flow still instructs users to pass the code in argv:
  `README.md:85`, `docs/guides/deployment.md:56`, and
  `docs/guides/getting-started.md:48`.

**Options.**
1. Read the pairing code from stdin, remove `--code`, and update the three
   guides plus the usage text.
2. Keep argv and formally amend `security.md` to accept the operational
   trade-off.
3. Add another secret source (environment variable, file descriptor, or prompt);
   this expands the contract and is not preferred.

**Recommendation.** Option 1. It removes the exposure at `ps`/shell history and
matches the existing security rule. Stdin is one line, already usable in a
non-interactive pipe, and needs no new credential configuration. The Worker can
keep `--hub-url`, `--worker-id`, and CA flags as arguments.

**Impact.** The pairing command changes; guides and help text must be updated.
No environment variable is added.

**Approval.** Security owner + Worker CLI maintainer. The documentation change
itself can land with the approved implementation.

**#97 status: decision-pending.** Disposition: deferred implementation + docs.

### WAPP-Q1 - What should an operator see when durable launch identity is missing?

**Baseline evidence.**
- `apps/worker/src/runtime/claims.rs:261-280` warns when `execution_ref` could
  not be saved after a successful spawn.
- `apps/worker/src/runtime/recovery.rs:62-74` warns when a registered record has
  no durable execution identity; it sends no signal, invents no Finish/cancel
  answer, and leaves the Slot occupied.
- `crates/worker/src/task_store.rs:218-221` keeps the Slot occupied until a
  Finish acknowledgement or an observed-gone group.
- `docs/architecture/worker-protocol.md:108` already says a Slot whose execution
  can never be shown to have ended stays occupied.

**Options.**
1. Accept the current operator outcome: warning logs, retained Slot, and a
   documented manual recovery step after operator verification.
2. Add a new HTTP/WSS observability field dedicated to "unknown execution".
3. Add a timed override that releases the Slot without proof.

**Recommendation.** Option 1. The supported outcome is: the Worker logs the
condition, keeps the claim/Slot, and an operator may stop the Worker, inspect the
Task directory and process group manually, and only then perform a documented
local cleanup. Option 3 violates the "release only on proof" rule. Option 2 is
larger telemetry scope and is not required for V1.

**Impact.** No new behavior; operators get a clear runbook.

**Approval.** Worker recovery owner; optionally add the runbook to
`harness-integration.md` later.

**#97 status: resolved.** Disposition: accepted operator outcome; no code change.

### WAPP-Q2 - Worker keeps retrying after a Hub mismatch

**Baseline evidence.**
- `apps/worker/src/runtime/session.rs:82-92` returns `WorkerMismatch` or
  `HubMismatch` from the handshake.
- `apps/worker/src/runtime.rs:341-363` catches every session error, logs it,
  clears the connection, backs off (capped at `MAX_BACKOFF`), and reconnects. It
  does not terminate the process.
- `docs/architecture/worker-protocol.md:47` says a Worker MUST disconnect when
  the Hub ID does not match, but does not say whether it may reconnect.

**Options.**
1. Keep reconnecting with backoff (current behavior) and document that
   "disconnect" is per-session.
2. Treat `HubMismatch`/`WorkerMismatch` as fatal: return an error from
   `connect_loop` and terminate the Worker with no further bearer sent.
3. Add a configurable retry limit or a new configuration knob.

**Recommendation.** Option 2. A Hub mismatch is a credential/configuration
error, not a transient network failure. Terminating fails closed and prevents
repeatedly sending a bearer to the wrong Hub. No new configuration is needed.
The coordinator/supervisor can restart the Worker after the operator fixes
`worker.yaml` or the credential binding.

**Impact.** The Worker process exits on mismatch instead of retrying. Operators
see a clear startup failure.

**Approval.** Security/Worker runtime owner; update `worker-protocol.md` with the
chosen meaning.

**#97 status: decision-pending.** Disposition: deferred behavior + contract change.

### WAPP-Q3 - Plaintext Hub URLs accepted for any host

**Baseline evidence.**
- `apps/worker/src/config.rs:82-90` accepts any `http` or `https` URL with a
  host. There is no loopback/private-host check.
- `apps/worker/src/wss.rs:109-123` uses TLS only for `wss://`; plain `ws://`
  becomes `HubStream::Plain`. The bearer is added at lines 130-132.
- `docs/architecture/security.md:9` says plaintext `ws://`/`http://` is for
  loopback or private container networks only, but defines no enforcement.

**Options.**
1. Warn for a non-loopback plaintext Hub URL and document that the restriction
   is operator policy, not enforced.
2. Reject non-loopback plaintext URLs in config validation.
3. Reject all plaintext URLs.

**Recommendation.** Option 2 if the contract is meant to be enforceable, because a
warning still sends the bearer in cleartext. Option 1 is the minimal code change
but requires `security.md` to say the rule is advisory. Rejecting all plaintext
would break the local demo and private-network deployments. Given the current
contract wording, use an Architecture Change Issue to choose between enforcement
and an explicit advisory rule.

**Impact.** Option 2 turns a misconfiguration into a startup error; Option 1 keeps
startup working but makes the risk visible.

**Approval.** Security owner + Architecture Change Issue.

**#97 status: decision-pending.** Disposition: deferred behavior + security text.

### WCORE-01 / M1 - Reopen the Harness child umask decision

**Baseline evidence.**
- `crates/worker/src/process_group/mod.rs:63-94` sets `umask(0o077)` in the
  forked child for every Harness and process executor. `isolate_child` also calls
  `setpgid(0, 0)`.
- `crates/worker/src/progress_watch.rs:135-145` requires the Task directory and
  the progress file to have no group/world bits.
- `crates/worker/src/adapter/mod.rs:165` tells the Harness that the Result file
  must be private mode `0600`; the Progress portion (lines 142-163) gives the path
  and size rules but does not repeat the mode contract per write.
- `docs/architecture/harness-integration.md:72-75` assigns `progress.json` and
  `result.md` to the Harness and says unsafe files are `Unreadable`. The child-wide
  umask is not a documented project-file policy.

**Options.**
1. Keep `umask(077)` for the whole child. Simple and guarantees private files,
   but changes permissions for unrelated operator project files.
2. Remove the child-wide umask; precreate the managed per-task `progress.json`
   with `0600`, keep the no-symlink/owner-only validation, and add the private
   write and atomic-replacement rules to the mandatory startup prompt. Do not
   precreate `result.md`; the Worker never creates it, and the prompt requires a
   private Result on creation.
3. Use an external sandbox/ACL or a per-directory mechanism to make only
   Myrlet-managed files private.

**Recommendation.** Option 2. It preserves the operator's umask for project files
while keeping managed private files protected. The ACI must settle two details:
the startup-prompt wording for ordinary and atomic writes, and whether the Worker
may precreate `progress.json`. Atomic replacement must produce `0600`; an unsafe
replacement remains `Unreadable` and is never reported. Add regression coverage
for both an ordinary write and a temp-file-plus-rename replacement.

**Impact.** Harness-created project files return to operator policy. A Harness
that writes Progress/Result with a permissive mode is rejected until it follows
the prompt. This is a prompt/ownership contract change and needs approval before
coding.

**Approval.** Architecture Change Issue + Worker/harness owner. `WCORE-01` and
`M1` share this resolution.

**#97 status: decision-pending.** Disposition: deferred implementation + prompt contract.

## Worker recovery and containment

### WCORE-05 - Converge recovery when launch identity was never persisted

**Baseline evidence.**
- `apps/worker/src/runtime/claims.rs:261-280` starts the Harness first and then
  persists `execution_ref`; a failed persistence leaves only an in-memory
  identity and logs a warning.
- `apps/worker/src/runtime/recovery.rs:62-74` sees the missing reference and
  deliberately leaves the process unprovable: no signal, no invented Finish or
  cancellation answer, Slot retained.
- `docs/architecture/worker-protocol.md:101-108` defines `executionRef`
  identity, the "anything else: uncertain" probe result, and the proof required
  to free a Slot.

**Options.**
1. Accept the current diagnostics and uncertainty; require operator proof before
   manual cleanup.
2. Add a durable pre-spawn attempt marker that can be resolved without a process
   identity.
3. Add a timeout that releases the Slot without proof.

**Recommendation.** Option 1. The code already does the only honest thing it can:
it refuses to fabricate termination. There is no supported way to prove a group
that was never recorded. Document the operator outcome (warning, occupied Slot,
manual inspection, no resubmission/Finish invention) and keep the current
behavior. Option 2 would need a new durable lifecycle concept; Option 3 violates
the Slot-release invariant.

**Impact.** No code change; recovery remains conservative.

**Approval.** Worker recovery owner; this record is the operator-facing outcome.

**#97 status: resolved.** Disposition: accepted as-is.

### WCORE-Q1 - Descendants outlive the leader during cancellation

**Baseline evidence.**
- `crates/worker/src/adapter/runner.rs:145-182` waits for the leader. If the
  leader exits but `group_alive(pgid)` is true, it keeps the Slot, consumes a
  cancellation request once, and answers it as unconfirmed (`send(false)`); it
  never signals the group after the leader was reaped.
- `crates/worker/src/process_group/mod.rs:96-145` signals the group only while
  the leader is unreaped; after reaping, signalling the numeric PGID could reach
  a recycled group.
- `docs/architecture/harness-integration.md:12` describes cancellation as
  signalling the process group and reporting what the backend answered, without
  claiming physical termination.
- `docs/architecture/worker-protocol.md:108` says an uncertain cancel keeps the
  Slot until the group is observed gone.

**Options.**
1. Accept the current `Uncertain` outcome for descendants that survive a reaped
   leader; document the example (`npm run dev &`).
2. Signal the process group after reaping, accepting PGID-reuse risk.
3. Introduce a stronger process-containment primitive (cgroup/PID namespace) as
   a new architecture.

**Recommendation.** Option 1. Option 2 can terminate an unrelated process group
and violates the current safety reasoning. Option 3 is a larger platform change.
The contract should say cancellation covers a live leader and the owned group
while it is provable; otherwise it answers `Uncertain` and the Slot stays held.

**Impact.** No behavior change; documentation becomes explicit about a known
limitation.

**Approval.** Harness/Worker owner + Architecture Change Issue if group signalling
is ever allowed.

**#97 status: resolved.** Disposition: accepted limitation; documentation should
be tightened in a follow-up.

### WCORE-Q2 - Process-group containment limit

**Baseline evidence.**
- `crates/worker/src/process_group/mod.rs:63-77` creates one new process group
  per child.
- `crates/worker/src/adapter/runner.rs:145-161` only probes `group_alive(pgid)`
  for that group; work that leaves the group is outside the observation.
- `docs/architecture/security.md:16-19` says Myrlet provides no process or
  sandbox isolation and the Harness has the Worker user's permissions.
- `docs/architecture/harness-integration.md:109,117-119` describes unrestricted
  launch and external VM/container isolation.

**Options.**
1. Accept and document the V1 scope: Myrlet observes the owned process group
   only; work that daemonizes or escapes the group is not represented.
2. Extend process control to cgroups/PID namespaces or another containment
   primitive.
3. Attempt to detect escaped descendants by scanning the process table.

**Recommendation.** Option 1. Option 3 is racy and cannot establish ownership;
Option 2 is an architecture change and contradicts the "no sandbox" boundary.
Document the supported scope and the requirement for external isolation.

**Impact.** No code change; clearer expectations for operators.

**Approval.** Architecture/security owner.

**#97 status: resolved.** Disposition: accepted V1 limitation; document in security
or harness-integration follow-up.

### WCORE-Q6 - Blocking lock held across fsync in async code

**Baseline evidence.**
- `crates/worker/src/task_store.rs:304-321` takes the write lock and calls
  `write` before inserting the new record.
- `crates/worker/src/task_store.rs:404-424` verifies the directory, serializes
  the record, and calls `write_private_file_atomic`, which fsyncs the file and
  parent directory.
- `apps/worker/src/runtime/blocking.rs:35-56` correctly offloads store mutations
  to `spawn_blocking`, so the fsync itself runs outside an async worker thread.
- Async readers still take the same `std::sync::RwLock` inline:
  `apps/worker/src/runtime/reports.rs:48,103,113,144` call `load_all`, and
  `task_store.rs:275-281` takes the read lock. A reader can therefore block a
  Tokio worker while the blocking-pool writer holds the lock across fsync.

**Options.**
1. Accept the V1 risk at current scale; keep the offloading and record the
   contention path.
2. Replace the lock with async ownership or a snapshot/copy-on-write index.
3. Reduce the critical section by writing the file outside the lock and using a
   compare-and-swap insert.

**Recommendation.** Option 1 for V1. The write is offloaded, and the remaining
impact is bounded by one local fsync; a redesign is not justified without
measurements. If profiling shows scheduler stalls, Option 3 is the smallest
follow-up. Record this as an accepted V1 risk in the architecture notes.

**Impact.** None now; residual read-lock stalls remain possible.

**Approval.** Worker runtime owner.

**#97 status: resolved.** Disposition: accepted V1 risk; document in architecture
notes if desired.

## CLI and harness integration

### X-05 - Remote Worker CLI cannot discover Hub URL or CA

**Baseline evidence.**
- `apps/cli/src/lib.rs:134-138` reads `MYRLET_HUB_URL`, `MYRLET_ADMIN_TOKEN`, and
  `MYRLET_HOME` from the environment, defaulting the Hub URL to
  `http://127.0.0.1:4140`.
- `crates/worker/src/adapter/runner.rs:76-87` builds the child command without
  setting any Worker-derived environment. The startup prompt tells the Harness to
  run `myrlet --json context show <task-id>` and `myrlet done <task-id>`
  (`crates/worker/src/adapter/mod.rs:168-170`).
- `docs/architecture/configuration.md:49` describes `MYRLET_HUB_URL` as a CLI
  variable, but the Worker never exports it. `docs/architecture/harness-integration.md:21`
  requires the context command; `configuration.md:14` defines `hubCaFile` only
  for the Worker.
- The Admin token half is CLI-03.

**Options.**
1. Have the Worker export its configured `hub` as `MYRLET_HUB_URL` to the Harness
   process in `runner.rs`; decide CA handling separately.
2. Add a new Worker/CLI configuration file or a new environment variable for the
   CA and URL.
3. Require the operator to preconfigure the Harness environment outside Myrlet.

**Recommendation.** Option 1. Reuse the existing `MYRLET_HUB_URL` name and derive
it from `worker.yaml`; do not add a new variable. CA handling is a separate
decision because the CLI currently has no CA override and remote Workers may use
a private CA. Until an Architecture Change Issue approves this, limit changes to
`configuration.md` and `harness-integration.md` documentation.

**Impact.** Harness-local CLI commands become usable on remote Workers. The CA
gap remains until the separate decision.

**Approval.** Architecture Change Issue + Worker/CLI maintainers.

**#97 status: decision-pending.** Disposition: deferred implementation + ACI.

### X-06 - Claim replay docs overstate terminal-Task behavior

**Baseline evidence.**
- `crates/store/src/claim.rs:74-92` returns the existing Task only when the
  stored status is `Dispatched`, the claimant matches, and the Slot matches.
  Any other already-claimed status returns `AlreadyClaimed` (`409`), including
  `Cancelled`.
- `docs/architecture/hub-api.md:185` says replay for a Task already claimed by
  the same Worker and Slot "returns the existing Task" without the dispatched
  condition.
- `docs/architecture/worker-protocol.md:36` says the Hub returns the same claimed
  Task to its original Worker and Slot, also without the terminal case.

**Options.**
1. Keep the safer code and correct both documents to say replay returns a Task
   only for `dispatched`; terminal Tasks return `409 AlreadyClaimed`.
2. Make the code return every existing Task regardless of state.
3. Return a special replay response for terminal Tasks.

**Recommendation.** Option 1. Returning a cancelled/finished Task as a successful
claim replay would hide the terminal state. No code change is needed.

**Impact.** Documentation only; clients see the actual `409` contract.

**Approval.** Hub API/Store owner.

**#97 status: decision-pending.** Disposition: deferred documentation change.

### CLI-03 - Worker and Owner commands prefer the admin token

**Baseline evidence.**
- `apps/cli/src/commands/mod.rs:87-106`: Admin-only commands require
  `MYRLET_ADMIN_TOKEN`; all other commands use the Admin token first when it is
  present and only fall back to `worker/credentials.json` otherwise.
- `apps/cli/src/lib.rs:28-32` documents that behavior.
- `docs/architecture/platform.md:43-47` says Worker and Owner operations
  authenticate with the Worker credential and Admin operations with the Admin
  token; it does not define precedence when both are available.
- A Harness that inherits `MYRLET_ADMIN_TOKEN` therefore performs ordinary Task
  commands with administrator authority.

**Options.**
1. Prefer the Worker credential when `MYRLET_HOME/worker/credentials.json`
   exists; use Admin only for Admin-only commands (recommended).
2. Keep the current Admin-first precedence and document it.
3. Require an explicit `--as-admin` flag for Admin credentials on non-admin
   commands.

**Recommendation.** Option 1. It matches `platform.md`'s tier wording and limits
accidental administrator authority. Admin commands keep using the Admin token;
a non-admin command with a Worker credential never silently becomes Admin. This
needs the pending Q3 "Tiered CLI authorization" decision and an Architecture
Change Issue before code changes; update HELP and add a CLI test for both
credential-present cases.

**Impact.** A Task command run with both credentials uses the Worker credential,
which may be less privileged; this is the intended least-privilege behavior.

**Approval.** Architecture Change Issue + CLI/security owner.

**#97 status: decision-pending.** Disposition: deferred implementation + ACI.

## Test structure and API edge decisions

### ST-Q1 - Decide whether begin_drain is reachable in production

**Baseline evidence.**
- `apps/worker/src/runtime.rs:169-172` starts `core.watch_drain_signal()`.
- `apps/worker/src/runtime.rs:309-323` handles `SIGUSR1` and calls
  `begin_drain()` in production.
- `docs/architecture/worker-protocol.md:116-124` documents `SIGUSR1` drain mode.
- The public `WorkerRuntime::begin_drain` at `runtime.rs:199-203` is
  `#[doc(hidden)]` observability/test API; integration tests use it
  (`apps/worker/tests/worker_session_test.rs:496-497`).

**Options.**
1. Keep `begin_drain` because production reaches drain through `SIGUSR1` and
   tests need deterministic control.
2. Delete the public method and drive tests only through `SIGTERM`.
3. Keep the method but make it test-only/feature-gated.

**Recommendation.** Option 1. The finding's premise (unreachable outside
shutdown) no longer holds at baseline: `SIGUSR1` is a documented production
entry point, while the public method remains a documented test hook. No code
change.

**Impact.** None.

**Approval.** Worker maintainer (informational).

**#97 status: resolved.** Disposition: closed by evidence.

### ST-Q4 - Where should cross-binary end-to-end tests live?

**Baseline evidence.**
- Cross-binary tests live in `apps/hub/tests/e2e_resilience/` with the shared
  harness at `apps/hub/tests/e2e_resilience/harness.rs:19-29`.
- The harness obtains the Hub binary from `CARGO_BIN_EXE_hub` and derives the
  sibling `worker` and `myrlet` paths, asserting all three exist.
- CI builds every workspace binary before running tests:
  `.github/workflows/ci.yml:61-65` runs `cargo build --workspace --bins`.
- `docs/contributing/e2e.md:5-12` already describes real hub + worker + CLI coverage
  but does not name the test directory.

**Options.**
1. Keep the current `apps/hub/tests/e2e_resilience` placement and document it.
2. Create a new workspace crate dedicated to cross-binary tests (requires an
   Architecture Change Issue).
3. Move the tests under one application that already builds all three binaries.

**Recommendation.** Option 1. It adds no crate, the existing harness already
builds/resolves all binaries, and CI explicitly builds the bins first. Document
the location in `docs/contributing/e2e.md` when that guide is next edited; rely on the
ST-28 mtime failure check mentioned by the finding.

**Impact.** No code change; no new crate.

**Approval.** Test/CI maintainer.

**#97 status: resolved.** Disposition: current placement accepted; documentation
follow-up only.

### SL-Qa - Unknown query parameters are silently ignored

**Baseline evidence.**
- `apps/hub/src/http/tasks.rs:98-113` (list) and `:235-247` (tree) contain
  `_ => {}` for unrecognized query names. A misspelled filter therefore returns
  an unfiltered/default result.
- `docs/architecture/hub-api.md:76-79` defines known filters and says an unknown
  `status` or malformed `cursor` is `400`, but says nothing about unknown query
  parameter names.

**Options.**
1. Reject every unknown query parameter with `400 BadRequest` in both handlers
   and document it.
2. Keep ignoring unknown parameters and document that behavior.
3. Reject unknown parameters only on routes where silently widening a result is
   dangerous.

**Recommendation.** Option 1. A typo should fail loudly rather than return a
broader result. V1 is pre-release, so there is no compatibility cost. Replace both
`_ => {}` arms with `bad_request`, update `hub-api.md`, and add handler tests for
unknown names on both routes.

**Impact.** Clients sending cache-busters or extra parameters would receive
`400`; such clients should stop adding unsupported query data.

**Approval.** Hub API owner.

**#97 status: decision-pending.** Disposition: deferred behavior + contract change.

### SL-Qb - Hand-rolled cursor parsing in the events route

**Baseline evidence.**
- `apps/hub/src/http/events/mod.rs:256-274` parses `Last-Event-ID` and scans the
  raw query string for `cursor=` manually.
- Other Task routes use `Query<HashMap<String, String>>`
  (`apps/hub/src/http/tasks.rs:91,229`).
- The behavior is equivalent for the supported single `cursor` parameter; the
  difference is maintainability, not a defect.

**Options.**
1. Refactor now to a `Query` extractor.
2. Leave it indefinitely.
3. Fold it into the shared extractor the next time the handler is touched
   (recommended by the finding).

**Recommendation.** Option 3. There is no behavior change worth a standalone PR;
doing it during the next events-route change keeps the diff focused. Record the
follow-up in the events module comment or the next PR checklist.

**Impact.** None now; future refactor only.

**Approval.** Hub API maintainer.

**#97 status: deferred.** Disposition: intentionally postponed to next touch.

## Review items

### A1 - Bound SSE replay work per commit (measurement method only)

**Baseline evidence.**
- `apps/hub/src/http/events/mod.rs:103-186` gives every subscriber its own
  wakeup loop; each wakeup calls `state.store.list_events_after(last_sent, ...)`
  at lines 174-177.
- `apps/hub/src/state.rs:78-95` coalesces the notification to the newest
  sequence; it does not share the replayed batch between subscribers.
- `apps/hub/src/http/events/mod.rs:72-75` performs the initial backfill through
  the same Store path, and `crates/store/src/events.rs:58-73` caps a read by the
  retention window.

**This entry deliberately records a measurement method, not a conclusion.**

**Measurement method.**
1. Build a release-mode Hub with a file-backed SQLite store and a fixed
   preloaded `hub_events` history. Keep the existing retention window and one
   Store permit.
2. Add temporary test-only instrumentation (tracing span or counter) around
   `HubStore::list_events_after` and the Store permit wait. Measure: calls per
   committed transaction, rows returned per call, wall time, and permit wait
   percentiles.
3. Drive the actual SSE endpoint with real clients, not a synthetic loop. Use
   subscriber counts N in {1, 10, 50, 100}, committed events per transaction B
   in {1, 10, 100}, and starting cursor positions at the head plus replay
   backlogs of 0, 100, 1,000, and the full retention window.
4. For each cell, run a warm-up, then a fixed steady-state window (for example
   60 seconds) while recording: Store permit wait p50/p95/p99, replay read
   duration p99, rows read per commit, Hub CPU, command-write latency p99, SSE
   delivery lag p99, and the count of `CursorExpired`/reconnect events.
5. Record the hardware, kernel, SQLite version, build profile, and exact commit.
   Run the baseline and any candidate sequentially on the same host; do not
   compare across different machines.
6. Validate SQL plan assumptions with `EXPLAIN QUERY PLAN` for the replay
   statement; do not infer row counts from code alone.
7. Candidate comparison: per-subscriber re-read (current) versus one ordered
   batch per commit shared by subscribers, then versus SQLite gap recovery. The
   candidate must preserve durable event order, cursor expiry, authorization
   rechecks, and shutdown behavior, and must be tested for a subscriber that
   joins mid-backfill.
8. Pre-register the change threshold with maintainers before running. A
   reasonable starting rule is to implement batching only if permit wait or
   command latency shows a material regression at N=100/B=10, or if replay
   reads dominate Hub CPU at the target deployment size. The threshold is a
   decision rule, not a measurement result.

**Options.**
1. Measure first; keep the current per-subscriber re-read if the result is
   within the accepted budget, otherwise prototype shared ordered batches.
2. Change to shared batches immediately without measurement.
3. Remove SSE replay or add a new external event log.

**Recommendation.** Option 1. Do not redesign from static inspection alone;
publish the measurements and let maintainers decide.

**Impact.** No behavior change in this task.

**Approval.** Hub performance owner + maintainers; any production instrumentation
or batching changes need the normal review.

**#97 status: decision-pending.** Disposition: measurement task; no code change here.

### A2 - Pre-release database upgrade policy for Slot reuse

**Baseline evidence.**
- `crates/store/src/schema.rs:166-173` creates the current indexes; it no longer
  creates `idx_tasks_active_claim`.
- A database created by an older pre-release build can still contain that
  obsolete index, so it can continue to reject reuse of an otherwise free Slot.
- `docs/architecture/storage.md:67` documents the pre-release in-place schema
  policy and says an incompatible database must be replaced with a fresh
  `hub.sqlite`, but it does not mention this specific obsolete index or its
  operational consequence.

**Options.**
1. Document the limitation and require a fresh `hub.sqlite` (or a manually
   verified `DROP INDEX`) for databases predating the removal.
2. Add an explicit startup migration that drops the obsolete index; this needs an
   exception to the no-migration policy.
3. Add a startup detection/warning that names the index and refuses to run until
   the operator resolves it.

**Recommendation.** Option 1 for V1. It is consistent with the existing
pre-release "start fresh" rule and changes no operator data. Mention the index
name, the symptom (Slot reuse rejected), and the backup/restore expectation. If
maintainers prefer not to ask for a fresh database, Option 2 needs an approved
Architecture Change before implementation.

**Impact.** Documentation only; operators choosing to keep an old database must
perform a manual step.

**Approval.** Maintainer/Architecture Change Issue for upgrade policy.

**#97 status: decision-pending.** Disposition: deferred policy/documentation.

### A3 - Bind queued coordination writes to the authenticated credential

**Baseline evidence.**
- `apps/hub/src/auth.rs:124-133` authenticates a bearer and returns only the
  Worker ID plus tier.
- `apps/hub/src/http/mod.rs:109-120` passes only that `Option<WorkerId>` into
  queued Store commands.
- The Store rechecks revocation and tier in the write transaction
  (`crates/store/src/access.rs:29-46`), but not that the credential presented at
  authentication is still the current verifier. Rotation changes
  `workers.token_sha256` (`crates/store/src/fleet.rs:19-53`) without changing the
  Worker ID, so a request authenticated with the old token before rotation can
  still commit after rotation if its tier/revocation state is otherwise valid.
- Existing ownership, tier, and connection checks must remain.

**Options.**
1. Carry a digest or opaque proof of the authenticated credential through the
   command and revalidate it in the same write transaction.
2. Add a credential version/epoch to the Worker row and require the queued write
   to present the current epoch.
3. Accept the window because WSS/SSE reconnects and trust events end most
   sessions; document it as a residual risk.

**Recommendation.** Option 1. It follows the existing "recheck current facts in
the write transaction" discipline without adding a new public state field. Add
coverage for a valid current credential, rotation, demotion, and revocation
through public command behavior, and keep secrets out of diagnostics. This is an
implementation/security follow-up outside a docs-only task.

**Impact.** A queued command authenticated before rotation would fail closed
instead of committing afterward.

**Approval.** Security + Store/Hub maintainers; no new HTTP shape is required.

**#97 status: deferred.** Disposition: implementation follow-up.

## Verification for this document

Only documentation changed, so no crate-specific Rust check or test is claimed.
The commands actually run on the committed head are recorded in `result.md` and
the PR body. The local format gate is:

```text
cargo fmt --all -- --check
```

No full-workspace test is run locally; GitHub CI owns the workspace suite.
