# Myrlet CLI Reference

Executable: `myrlet`.

This is the authoritative reference for exact CLI syntax and behavior. The [Myrlet agent skill](../SKILL.md) and the public [Guides](https://github.com/myrlet/myrlet/blob/main/docs/guides/getting-started.md) show task-oriented examples and link here instead of restating the full surface. Authorization semantics remain owned by [Authorization](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#principals-and-permission-tiers); this file records which credential each command needs.

## Commands

| Command | Credential | Purpose |
| --- | --- | --- |
| `myrlet [--json] tasks list [--limit <n>] [--status <s>] [--parent-task-id <id>] [--workspace <id>] [--claimed-worker-id <wkr_…>] [--owner-worker-id <wkr_…>] [--cursor <c>]` | Owner or Admin | Global Task summaries, newest-first; filters combine with `AND`, `--cursor` continues from a prior page's `nextCursor` |
| `myrlet [--json] tasks show <id>` | Worker, Owner, or Admin | One Task: full for the Worker's claimed Task, Owner/Admin, or a one-hop summary for a directly related Task |
| `myrlet [--json] tasks tree <id> [--direction ancestors\|descendants] [--max-depth <n>] [--limit <n>]` | Worker, Owner, or Admin | Bounded ancestors/descendants for Owner/Admin; Worker access anchors to its claimed Task and returns one-hop related summaries |
| `myrlet [--json] tasks eligibility <id>` | Worker, Owner, or Admin | Whether a Task is claimable right now and which unfinished prerequisites block it; Owner/Admin for any Task, a Worker for its claimed or directly related Task |
| `myrlet [--json] tasks activity <id> [--after <seq>] [--limit <n>]` | Worker, Owner, or Admin | The Task's ordered Activity timeline; the claiming Worker for its own Task, Owner/Admin for any Task |
| `myrlet [--json] workers list` | Owner or Admin | Enrolled Workers, tier, approval, and scheduling inventory |
| `myrlet [--json] workers show <id>` | Owner or Admin | One Worker, tier, approval, scheduling inventory (with derived `unknownCapabilities`), and claimable Task IDs |
| `myrlet [--json] events watch [--cursor <seq>] [--limit <n>]` | Owner or Admin | Long-running Snapshot and event lines plus the SSE event stream; `--json` emits NDJSON, the default is human-readable; reconnects on EOF and transient errors (see [Events Watch](#events-watch)) |
| `myrlet [--json] tasks submit [--idempotency-key <key>] --title <t> --prompt <p> [--parent-task-id <id>] [--source-task-id <id>] [--workspace <id>] [--depends-on <id>]... [--tag <tag>]... [--capability <name>]... [--input <json>] [--expected-output <json>] [--ref <string>]... [--preferred-worker-id <wkr_…>] [--preferred-role <role>] [--preferred-executor-kind claude\|codex\|pi\|process] [--preferred-model <model>] [--timeout-seconds <n>]` | Owner or Admin | Submit inline; `--workspace` defaults to `general`, `--capability` names come from the Hub capability list, `--input`/`--expected-output` take JSON values, and the `--preferred-*` flags set soft routing preferences. Omit `--preferred-model` for the Harness default; an explicit value passes through verbatim and need not appear in the Worker's advisory Executor model list |
| `myrlet [--json] tasks submit --file <def.json> [--idempotency-key <key>]` | Owner or Admin | Submit from a full `TaskDefinition` |
| `myrlet [--json] tasks retry <id> [--idempotency-key <key>]` | Owner or Admin | Business retry: read `<id>`'s definition and submit a **new** Task with the same definition and `sourceTaskId` = `<id>`; never cancels or replaces the source |
| `myrlet [--json] tasks import --file <bundle> [--idempotency-key <key>]` | Owner or Admin | Atomically submit up to 100 Tasks from a Bundle |
| `myrlet [--json] tasks update <id> [--title <t>] [--prompt <p>] [--workspace <id>] [--depends-on <id>…] [--capability <name>…] [--clear-capabilities] [--preferred-worker-id <wkr_…>] [--clear-preferred-worker] [--preferred-role <r>] [--clear-preferred-role] [--preferred-executor-kind claude\|codex\|pi\|process] [--clear-preferred-executor-kind] [--file <update.json>] [--idempotency-key <key>]` | Owner or Admin | Edit an unclaimed Task. Every omitted field stays unchanged; `--workspace` must reference an existing Workspace; `--capability` replaces `requiredCapabilities` and `--clear-capabilities` empties it; the `--preferred-*` flags set a soft preference and their `--clear-preferred-*` counterparts clear it (`null`). A value flag and its `--clear-…` flag conflict, and at least one option is required. `--file` takes a JSON object of fields to change and may supply the base routing. Never editable: `parentTaskId`, `sourceTaskId`, `clientRef` |
| `myrlet [--json] tasks cancel <id> [--reason <t>] [--idempotency-key <key>]` | Owner or Admin | Cancel a non-terminal Task |
| `myrlet [--json] tasks finish <id> [--idempotency-key <key>]` | Owner or Admin | Finish a coordination-only Task that was never claimed |
| `myrlet [--json] tasks take <id> [--idempotency-key <key>]` | Owner or Admin | Take ownership of a Task; emits `task.owner_changed` |
| `myrlet progress sync <task-id>` | local socket | Ask the Worker to reconcile the Harness-written `progress.json`; the CLI supplies no path or body |
| `myrlet done <task-id>` | local socket | Harness finished its work; requests Result sync and Finish |
| `myrlet result check <task-id>` | local socket | Advisory Markdown feedback; never blocks |
| `myrlet result sync <task-id>` | local socket | Reconcile the Hub Result copy now |
| `myrlet result status <task-id>` | local socket | Compare local and Hub copies without writing |
| `myrlet deliverable artifact add <task-id> <path>` | local socket | Stage one local file and register it as an Artifact; a relative path is resolved against the Harness working directory |
| `myrlet deliverable artifact remove <task-id> <artifact-id>` | local socket | Remove one pending or confirmed Artifact; affects only that Artifact |
| `myrlet deliverable link add <task-id> <url> [--title <title>]` | local socket | Register one external HTTP(S) Link |
| `myrlet deliverable link remove <task-id> <link-id>` | local socket | Remove one Link |
| `myrlet [--json] workers enroll [--ttl-seconds <n>] [--suggested-worker-id <wkr_…>]` | Admin | Operator bootstrap: issue a one-time pairing code; `--suggested-worker-id` supplies a default Worker ID when pairing omits one |
| `myrlet [--json] workers rotate <id>` / `workers revoke <id>` | Admin | Operator credential administration |
| `myrlet [--json] workers approve <id>` | Admin | Admit a pending Worker to scheduling; repeating it succeeds |
| `myrlet [--json] workers update <id> [--permission-tier worker\|owner] [--name <t>] [--role <r>]...` | Admin | Set any present Worker attribute (permission tier, display `name`, `roles`); never creates a credential or Agent identity |
| `myrlet [--json] capabilities list` | Any authenticated tier | The Hub's Admin-managed capability list |
| `myrlet [--json] stats` | Owner or Admin | Read-only Hub operations overview: online/offline/pending Workers, Task counts per status, and the queued backlog |
| `myrlet [--json] capabilities add <name> --description <text>` | Admin | Add a capability name to the list |
| `myrlet [--json] capabilities remove <name>` | Admin | Remove a capability name; fails while a non-terminal Task still requires it |
| `myrlet [--json] workspaces list` | Owner or Admin | The logical Workspace catalog, id-ordered |
| `myrlet [--json] workspaces show <id>` | Owner or Admin | One Workspace |
| `myrlet [--json] workspaces add <id> --name <name>` | Admin | Create a Workspace; a duplicate id is a conflict |
| `myrlet [--json] workspaces update <id> --name <name>` | Admin | Rename a Workspace |
| `myrlet [--json] workspaces remove <id>` | Admin | Delete an unreferenced Workspace; `general` and referenced Workspaces are protected |
| `myrlet [--json] prompts list` | Owner or Admin | The current Hub-managed prompt catalog |
| `myrlet [--json] prompts read <name>` | Owner or Admin | One current prompt and its text |
| `myrlet [--json] prompts put <name> --file <path>` | Admin | Publish or replace one prompt |
| `myrlet [--json] skills list` | Owner or Admin | The current Hub-managed skill catalog with file metadata |
| `myrlet [--json] skills read <name>` | Owner or Admin | One current skill directory and every file |
| `myrlet [--json] skills put <name> <directory>` | Admin | Publish or replace one skill directory; symlinks and non-UTF-8 files are rejected |
| `myrlet [--json] bindings show <scope>` | Owner or Admin | One scope's ordered prompts and skill set |
| `myrlet [--json] bindings set <scope> [--prompt <name>]... [--skill <name>]...` | Admin | Replace both binding lists at `hub`, `workspace:<id>`, or `worker:<id>` |
| `myrlet [--json] context show <task-id>` | None; local Worker socket | Bounded claim-captured prompt/skill index for one registered Task |
| `myrlet [--json] context prompts read <task-id> [name] [--cursor <c>]` | None; local Worker socket | Effective claim-captured prompt texts in order, or one named prompt, as a bounded page |
| `myrlet [--json] context skills read <task-id> <name> [path] [--cursor <c>]` | None; local Worker socket | The selected skill's `SKILL.md` or one relative file, as a bounded page |
| `myrlet [--json] policy show` | Owner or Admin | Read the Worker approval policy |
| `myrlet [--json] policy set --auto-approve <bool>` | Admin | Enable or disable automatic Worker approval |
| `myrlet [--json] auth login` | None; Device Authorization | Start Device Authorization, show the request ID/user code/verification URL, poll, and store the one-time credential at `$MYRLET_HOME/credentials.json` (`0600`) |
| `myrlet [--json] auth status` | None | Show the stored Admin credential's Hub origin and credential ID without sending it |
| `myrlet [--json] auth logout` | None | Clear the local Admin credential file; does not revoke the server-side credential |
| `myrlet [--json] auth devices list` | Admin | Pending Admin CLI Device Authorization requests and issued Admin CLI credentials (their IDs are what `auth devices revoke` takes); device codes are never shown |
| `myrlet [--json] auth devices approve <request-id>` | Admin | Approve one pending Device Authorization request |
| `myrlet [--json] auth devices deny <request-id>` | Admin | Deny one pending Device Authorization request |
| `myrlet [--json] auth devices revoke <credential-id>` | Admin | Revoke another Admin CLI credential; self-revocation is refused |
| `myrlet [--json] auth web-token rotate` | Admin CLI only | Rotate the shared Web Admin Token; prints the new token once |
| `myrlet [--json] auth local devices list` | Local Root | Pending Device Authorization requests and issued credentials over `$MYRLET_HOME/hub/admin.sock` |
| `myrlet [--json] auth local devices approve <request-id>` | Local Root | Approve one request over the local socket |
| `myrlet [--json] auth local devices deny <request-id>` | Local Root | Deny one request over the local socket |
| `myrlet [--json] auth local devices revoke <credential-id>` | Local Root | Revoke one Admin CLI credential over the local socket |
| `myrlet [--json] auth local devices revoke-all` | Local Root | Revoke every remote Admin credential, clear the Web token, and invalidate pending requests |
| `myrlet [--json] auth local web-token create` | Local Root | Create the initial Web Admin Token; prints it once |
| `myrlet [--json] auth local web-token rotate` | Local Root | Replace the Web Admin Token; prints it once |

`--json` may appear before or after the subcommand. Diagnostics write to `stderr`; structured output writes to `stdout`.

`--idempotency-key` is optional on Task mutations; when omitted the CLI generates a fresh key. Supply an explicit key when you may retry the same request after a lost response.

## Events Watch

`myrlet events watch` is a long-running Owner or Admin command that follows the Hub event log. It prints one Snapshot line, then one line per event, and keeps streaming until `--limit` is reached or the process is stopped. The current end of the log is not an exit condition.

- **Output.** `--json` prints one JSON object per line: `{"type":"snapshot","snapshot":…}` first, then `{"type":"event","event":…}`. Without `--json` the lines are `snapshot: <n> task(s), <n> worker(s), eventCursor <seq>` and `event <seq> <kind> at <createdAtMs>`. Snapshot lines are never events and never count toward `--limit`.
- **Start and cursor.** The command always reads `GET /v1/snapshot` first and prints that Snapshot line. `--cursor <seq>` resumes after that sequence (sent as `Last-Event-ID`); without it, the initial Snapshot's `eventCursor` is the starting point. A failure to read a Snapshot is fatal (`exit 1`), even when the underlying error would be retryable on the event stream.
- **Clean EOF.** A closed event stream is a normal reconnect, not an exit: the command reopens `GET /v1/events` with the last sequence it printed and continues, without printing another Snapshot line. The stream resumes after the last printed event, and the reopen waits for the current reconnect delay (below).
- **Transient errors and backoff.** Transport failures (connect, DNS, TLS, or response-read failures) and HTTP `408`, `429`, `502`, `503`, and `504` are retried indefinitely from the last printed sequence. These retries print no diagnostic line. The delay starts at 500 ms and doubles — 500 ms, 1 s, 2 s, 4 s, 8 s, then 10 s — with a **10 s cap on the delay**, not on the number of attempts. A stream that delivered at least one event restarts the delay at 500 ms; a stream that closed without delivering keeps the current delay growing. There is no finite retry limit or give-up timer.
- **Expired cursor.** HTTP `410 CursorExpired` is the only reconnect that re-anchors: the command re-reads the Snapshot, prints a new Snapshot line, resets the delay, and resumes after the new Snapshot's `eventCursor`. Events between the expired cursor and the new cursor are not emitted as event lines; the new Snapshot carries their resulting state. This is the only case that prints a second or later Snapshot line.
- **Fatal errors.** Any other error exits immediately with code `1` and an `error: …` line on `stderr`: for example `401 Unauthorized`, `403` for an insufficient tier, other non-retryable HTTP statuses such as `500`, an undecodable Snapshot or SSE frame, an SSE frame over the buffer limit, an invalid Hub URL, or a write failure. These are never retried.
- **Stopping.** There is no shutdown command and the CLI installs no signal handler. `Ctrl-C` (`SIGINT`) or `SIGTERM` terminates the process; a shell reports status `130` or `143`. The command writes each line to `stdout` and never calls `flush()` itself, so termination by signal is not a synchronized stop: no guarantee is made that a line written immediately before it has already reached the reader. `--limit <n>` is the clean stop: it exits `0` immediately after the n-th event of this invocation, counting replayed events and never Snapshot lines. `--limit 0` prints the initial Snapshot and exits `0` without opening the event stream. `--limit` is not a Hub query parameter, and reconnects neither reset the count nor cause an early exit.
- **Exit codes.** `0` after `--limit` is satisfied; `1` for a fatal Hub, network, decode, or I/O error; `2` for CLI usage. Reaching the end of the log alone is not an exit.

## Credentials and Tiers

The CLI presents the credential the command needs and never selects or infers a tier; the Hub decides.

- Credential lookup order is: explicit `MYRLET_ADMIN_TOKEN`, a readable root-level `$MYRLET_HOME/credentials.json`, then `$MYRLET_HOME/worker/credentials.json` only when the root-level file is absent or unreadable. A readable but Hub-rejected or Hub-mismatched Admin credential fails closed; it never silently downgrades to Worker authority.
- Admin commands (`workers enroll/rotate/revoke/approve/update`, `capabilities add/remove`, `workspaces add/update/remove`, `prompts put`, `skills put`, `bindings set`, `policy set`, and the `auth` family) require an Admin credential. They never fall back to a Worker credential.
- A Worker or Owner Agent uses the Hub-issued Worker credential at `$MYRLET_HOME/worker/credentials.json`. A `worker`-tier credential is limited to its claimed Task and one-hop related summaries; an `owner`-tier credential adds global reads and Task coordination under the Task ownership rules.
- `myrlet auth login` obtains a per-device Admin CLI credential through Device Authorization; it stores `hubId`, the canonical Hub origin, a credential ID, and the token at `$MYRLET_HOME/credentials.json` (`0600`). `myrlet auth logout` clears that file but does not revoke the server-side credential.
- Before sending a stored Admin credential, the CLI checks that the configured Hub origin matches the stored origin and probes `GET /v1/health` for the stored `hubId`; a mismatch fails locally without sending the token. `MYRLET_ADMIN_TOKEN`, when set, is an ordinary revocable Admin credential and is sent only to the configured Hub.
- `myrlet auth local ...` selects Hub Local Root only. It connects to `$MYRLET_HOME/hub/admin.sock`, ignores `MYRLET_HUB_URL` and `MYRLET_ADMIN_TOKEN`, and never falls back to HTTP; the Hub accepts it only from the OS administrator.
- A valid credential with an insufficient tier receives `403 Forbidden` with `requiredTier` and `currentTier`; an owner-tier Worker without authority on the Task receives `403 NotTaskOwner` with no tier fields. An invalid or missing credential receives `401`. A Task outside a Worker's visibility boundary reads as `404`.

The tier model is owned by [Authorization — Principals and permission tiers](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#principals-and-permission-tiers); read visibility by [Authorization — Task read visibility](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#task-read-visibility).

`tasks show` returns the full record when the caller may read it in full; a Worker reading a directly related Task receives only a limited `{ "summary": … }` object (no `task`, `related`, or `relatedTruncated`), and a full read has no `summary` key. Task writes require authority on the Task (effective ownership of the Task or an ancestor); the CLI never decides whether the write is allowed and always lets the Hub answer. A related list reports `relatedTruncated: true` when a Task has more direct relatives than the bounded page shows. Owner/Admin read Activity item bodies through `GET /v1/tasks/{id}/activity?after=<seq>&limit=<n>`.

## Task Ownership

Ownership authority is owned by [Authorization — Task ownership](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#task-ownership): a Worker may manage a Task only if it is the effective owner of that Task or of an ancestor. A Task submitted with a Worker credential is owned by that Worker; an Admin-submitted Task has no owner. Any owner-tier Worker may take ownership with `POST /v1/tasks/{id}/owner` (or `myrlet tasks take <id>`), which emits `task.owner_changed`. The executing Worker gains no authority from its claim.

## Worker Trust

The Hub enables the `requireWorkerApproval` gate by default. A newly paired Worker is `pending` and claims nothing until an Admin runs `workers approve`; the gate is owned by [Authorization — Worker trust and approval](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#worker-trust-and-approval). The Hub schedules against the latest inventory the Worker reports in `worker.hello`, so there is no separate configuration-apply step. The policy is readable and editable through the Hub API (`GET`/`PATCH /v1/settings/security-trust`), the Web Settings **Security & Trust** group, and `myrlet policy show` / `myrlet policy set --auto-approve <bool>`.

Task `requiredCapabilities` and a Worker's `worker.yaml` `capabilities` must name entries in the Hub's Admin-managed list; see [Authorization — Capability list](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#capability-list).

## Execution-local Commands

`context show`, `context prompts read`, `context skills read`, `progress sync`, `done`, `result check`, `result sync`, `result status`, `deliverable artifact add`, `deliverable artifact remove`, `deliverable link add`, and `deliverable link remove` take **no Hub credential**. They write one JSON request to `$MYRLET_HOME/worker/control.sock` and print a `LocalReply` that separates `localReceipt` from `hubConfirmed`. A Task ID this Worker never registered is rejected locally. The context commands read the complete prompts and skill files captured by that Task's first committed claim; they never reread the mutable Hub catalog and keep working while the Hub is unreachable. A partial page returns `nextCursor` and `done: false`; the final page returns `nextCursor: null` and `done: true`. The control-socket rule is owned by [Worker protocol — Worker local state, control socket, and shutdown](https://github.com/myrlet/myrlet/blob/main/docs/architecture/worker-protocol.md#worker-local-state-control-socket-and-shutdown).

`deliverable artifact add` copies the file into the Worker's private Task staging directory, persists the pending intent, and returns `artifactId`. It rejects a missing path, a symlink, a non-regular file, an invalid display filename, or a file over the fixed Artifact bound. `deliverableOutcome` states the Hub result: `confirmed` (the Hub acknowledged the operation), `pending` (not yet acknowledged but still retryable, including while disconnected), or `rejected` (the Hub permanently refused it and the Worker discarded the local intent). `hubConfirmed` is true only for `confirmed`. `deliverable link add` stores only the URL and optional title; Myrlet never fetches the resource. `deliverable artifact remove` and `deliverable link remove` remove exactly one entry and leave the other Deliverable parts untouched. The complete operation, retention, and authorization rules are owned by [Deliverables](https://github.com/myrlet/myrlet/blob/main/docs/architecture/deliverables.md).

`progress sync <task-id>` asks the Worker to reread its recorded `progress.json`, validate and normalize the whole report, and send it only if it changed. It never requests Finish. A local receipt alone does not confirm Hub storage: `hubConfirmed` is true only for the current normalized value with a known Hub acknowledgement, and a valid report awaiting delivery is pending and unconfirmed. On invalid input the `outcome` names the validation failure and the Worker makes no Hub write; if the socket is unavailable there is no local receipt at all. See [Worker protocol — Progress sync](https://github.com/myrlet/myrlet/blob/main/docs/architecture/worker-protocol.md#progress-sync).

## Environment & Exit Codes

- `MYRLET_HUB_URL`: Hub base URL (default `http://127.0.0.1:4140`).
- `MYRLET_HUB_CA_FILE`: optional additional PEM CA bundle for a private-CA Hub; the CLI still verifies the chain and hostname.
- `MYRLET_ADMIN_TOKEN`: optional CLI-only Admin override for non-interactive use (never printed, never grants Local Root); sent only to the configured Hub.
- `MYRLET_HOME`: data root; supplies the stored Admin credential and the Worker credential, and locates the Worker control socket and the Hub-local `hub/admin.sock`.
- Exit codes: `0` success, `1` Hub/network/decode/IO error, `2` CLI usage or missing env.
