# Myrlet CLI Reference

Executable: `myrlet`.

## Commands

| Command | Credential | Purpose |
| --- | --- | --- |
| `myrlet [--json] tasks list [--limit <n>] [--status <s>] [--parent-task-id <id>] [--workspace <id>] [--claimed-worker-id <wkr_…>] [--owner-worker-id <wkr_…>] [--cursor <c>]` | Owner or Admin | Global Task summaries, newest-first; filters combine with `AND`, `--cursor` continues from a prior page's `nextCursor` |
| `myrlet [--json] tasks show <id>` | Worker, Owner, or Admin | One Task: full for the Worker's claimed Task, Owner/Admin, or a one-hop summary for a directly related Task |
| `myrlet [--json] tasks tree <id>` | Worker, Owner, or Admin | Bounded ancestors/descendants for Owner/Admin; Worker access anchors to its claimed Task and returns one-hop related summaries |
| `myrlet [--json] tasks eligibility <id>` | Worker, Owner, or Admin | Whether a Task is claimable right now and which unfinished prerequisites block it; Owner/Admin for any Task, a Worker for its claimed or directly related Task |
| `myrlet [--json] tasks activity <id> [--after <seq>] [--limit <n>]` | Worker, Owner, or Admin | The Task's ordered Activity timeline; the claiming Worker for its own Task, Owner/Admin for any Task |
| `myrlet [--json] workers list` | Owner or Admin | Enrolled Workers, tier, approval, and scheduling inventory |
| `myrlet [--json] workers show <id>` | Owner or Admin | One Worker, tier, approval, scheduling inventory (with derived `unknownCapabilities`), and claimable Task IDs |
| `myrlet [--json] events watch [--cursor <seq>] [--limit <n>]` | Owner or Admin | NDJSON snapshots and SSE invalidation hints |
| `myrlet [--json] tasks submit --idempotency-key <key> --title <t> --prompt <p>` | Owner or Admin | Submit inline; add `--parent-task-id`, `--workspace` (default `general`), `--depends-on`, `--capability` (names from the Hub capability list), `--input`/`--expected-output` (JSON values), `--ref` (repeatable), `--preferred-executor-kind` |
| `myrlet [--json] tasks submit --file <def.json> --idempotency-key <key>` | Owner or Admin | Submit from a full `TaskDefinition` |
| `myrlet [--json] tasks retry <id> [--idempotency-key <key>]` | Owner or Admin | Business retry: read `<id>`'s definition and submit a **new** Task with the same definition and `sourceTaskId` = `<id>`; never cancels or replaces the source |
| `myrlet [--json] tasks import --file <bundle> --idempotency-key <key>` | Owner or Admin | Atomically submit up to 100 Tasks from a Bundle |
| `myrlet [--json] tasks update <id> [--title <t>] [--prompt <p>] [--workspace <id>] [--depends-on <id>…] [--capability <name>…] [--clear-capabilities] [--preferred-worker-id <wkr_…>] [--clear-preferred-worker] [--preferred-role <r>] [--clear-preferred-role] [--preferred-executor-kind claude\|codex\|pi\|process] [--clear-preferred-executor-kind] [--file <update.json>] [--idempotency-key <key>]` | Owner or Admin | Edit an unclaimed Task. Every omitted field stays unchanged; `--workspace` must reference an existing Workspace; `--capability` replaces `requiredCapabilities` and `--clear-capabilities` empties it; the `--preferred-*` flags set a soft preference and their `--clear-preferred-*` counterparts clear it (`null`). A value flag and its `--clear-…` flag conflict, and at least one option is required. `--file` takes a JSON object of fields to change and may supply the base routing. Never editable: `parentTaskId`, `sourceTaskId`, `clientRef` |
| `myrlet [--json] tasks cancel <id> [--reason <t>] [--idempotency-key <key>]` | Owner or Admin | Cancel a non-terminal Task |
| `myrlet [--json] tasks finish <id> [--idempotency-key <key>]` | Owner or Admin | Finish a coordination-only Task that was never claimed |
| `myrlet [--json] tasks take <id> [--idempotency-key <key>]` | Owner or Admin | Take ownership of a Task; emits `task.owner_changed` |
| `myrlet progress sync <task-id>` | local socket | Ask the Worker to reconcile the Harness-written `progress.json`; the CLI supplies no path or body |
| `myrlet done <task-id>` | local socket | Harness finished its work; requests Result sync and Finish |
| `myrlet result check <task-id>` | local socket | Advisory Markdown feedback; never blocks |
| `myrlet result sync <task-id>` | local socket | Reconcile the Hub Result copy now |
| `myrlet result status <task-id>` | local socket | Compare local and Hub copies without writing |
| `myrlet [--json] workers enroll [--ttl-seconds <n>]` | Admin | Operator bootstrap: issue a one-time pairing code |
| `myrlet [--json] workers rotate <id>` / `workers revoke <id>` | Admin | Operator credential administration |
| `myrlet [--json] workers approve <id>` | Admin | Admit a pending Worker to scheduling; repeating it succeeds |
| `myrlet [--json] workers update <id> [--permission-tier worker\|owner] [--name <t>] [--role <r>]...` | Admin | Set any present Worker attribute (permission tier, display `name`, `roles`); never creates a credential or Agent identity |
| `myrlet [--json] capabilities list` | Any authenticated tier | The Hub's Admin-managed capability list |
| `myrlet [--json] stats` | Owner or Admin | Read-only Hub operations overview: online/offline/pending Workers, Task counts per status, and the queued backlog |
| `myrlet [--json] capabilities add <name> --description <text>` | Admin | Add a capability name to the list |
| `myrlet [--json] capabilities remove <name>` | Admin | Remove a capability name; fails while a non-terminal Task still requires it |
| `myrlet [--json] workspaces list` | Owner or Admin | The logical Workspace catalog, id-ordered |
| `myrlet [--json] workspaces show <id>` | Owner or Admin | One Workspace, including its prompt |
| `myrlet [--json] workspaces add <id> --name <name> [--prompt <text>]` | Admin | Create a Workspace; a duplicate id is a conflict |
| `myrlet [--json] workspaces update <id> [--name <name>] [--prompt <text> \| --clear-prompt]` | Admin | Update a Workspace; `--clear-prompt` removes its prompt |
| `myrlet [--json] workspaces remove <id>` | Admin | Delete an unreferenced Workspace; `general` and referenced Workspaces are protected |
| `myrlet [--json] context show <task-id>` | None; local Worker socket | Claim-captured Workspace and Worker prompt context for one registered Task |
| `myrlet [--json] policy show` | Owner or Admin | Read the Worker approval policy |
| `myrlet [--json] policy set [--auto-approve <bool>]` | Admin | Enable/disable automatic Worker approval |

`--json` may appear before or after the subcommand. Diagnostics write to `stderr`; structured output writes to `stdout`.

## Credentials and Tiers

The CLI presents the credential the command needs and never selects or infers a tier; the Hub decides.

- Admin commands (`workers enroll/rotate/revoke/approve/update`, `capabilities add/remove`, `workspaces add/update/remove`, `policy set`) require `MYRLET_ADMIN_TOKEN`. They never fall back to a Worker credential.
- Worker and Owner commands use the Hub-issued Worker credential at `$MYRLET_HOME/worker/credentials.json` when no Admin token is set. A `worker`-tier credential is limited to its claimed Task and one-hop related summaries; an `owner`-tier credential adds global reads and Task coordination under the Task ownership rules.
- With `MYRLET_ADMIN_TOKEN` set, every command uses the Admin credential. The Admin principal cannot impersonate Worker execution operations.
- A valid credential with an insufficient tier receives `403 Forbidden` with `requiredTier` and `currentTier`; an owner-tier Worker without authority on the Task receives `403 NotTaskOwner` with no tier fields. An invalid or missing credential receives `401`. A Task outside a Worker's visibility boundary reads as `404`.

The tier model is owned by [Authorization — Principals and permission tiers](../../../docs/architecture/authorization.md#principals-and-permission-tiers); read visibility by [Authorization — Task read visibility](../../../docs/architecture/authorization.md#task-read-visibility).

`tasks show` returns the full record when the caller may read it in full, and a limited summary (`task: null`, populated `summary`) when a Worker reads a directly related Task. Task writes require authority on the Task (effective ownership of the Task or an ancestor); the CLI never decides whether the write is allowed and always lets the Hub answer. A related list reports `relatedTruncated: true` when a Task has more direct relatives than the bounded page shows. Owner/Admin read Activity item bodies through `GET /v1/tasks/{id}/activity?after=<seq>&limit=<n>`.

## Task Ownership

Ownership authority is owned by [Authorization — Task ownership](../../../docs/architecture/authorization.md#task-ownership): a Worker may manage a Task only if it is the effective owner of that Task or of an ancestor. A Task submitted with a Worker credential is owned by that Worker; an Admin-submitted Task has no owner. Any owner-tier Worker may take ownership with `POST /v1/tasks/{id}/owner` (or `myrlet tasks take <id>`), which emits `task.owner_changed`. The executing Worker gains no authority from its claim.

## Worker Trust

The Hub enables the `requireWorkerApproval` gate by default. A newly paired Worker is `pending` and claims nothing until an Admin runs `workers approve`; the gate is owned by [Authorization — Worker trust and approval](../../../docs/architecture/authorization.md#worker-trust-and-approval). The Hub schedules against the latest inventory the Worker reports in `worker.hello`, so there is no separate configuration-apply step. The policy is readable and editable through the Hub API (`GET`/`PATCH /v1/settings/security-trust`), the Web Settings **Security & Trust** group, and `myrlet policy show` / `myrlet policy set [--auto-approve <bool>]`.

Task `requiredCapabilities` and a Worker's `worker.yaml` `capabilities` must name entries in the Hub's Admin-managed list; see [Authorization — Capability list](../../../docs/architecture/authorization.md#capability-list).

## Execution-local Commands

`context show`, `progress sync`, `done`, `result check`, `result sync`, and `result status` take **no Hub credential**. They write one JSON request to `$MYRLET_HOME/worker/control.sock` and print a `LocalReply` that separates `localReceipt` from `hubConfirmed`. A Task ID this Worker never registered is rejected locally. `context show <task-id>` returns the Workspace and Worker prompts captured by that Task's first committed claim; it never rereads the mutable Hub catalog or current `worker.yaml`. The control-socket rule is owned by [Worker protocol — Worker local state, control socket, and shutdown](../../../docs/architecture/worker-protocol.md#worker-local-state-control-socket-and-shutdown).

`progress sync <task-id>` asks the Worker to reread its recorded `progress.json`, validate and normalize the whole report, and send it only if it changed. It never requests Finish. A local receipt alone does not confirm Hub storage: `hubConfirmed` is true only for the current normalized value with a known Hub acknowledgement, and a valid report awaiting delivery is pending and unconfirmed. On invalid input the `outcome` names the validation failure and the Worker makes no Hub write; if the socket is unavailable there is no local receipt at all. See [Worker protocol — Progress sync](../../../docs/architecture/worker-protocol.md#progress-sync).

## Environment & Exit Codes

- `MYRLET_HUB_URL`: Hub base URL (default `http://127.0.0.1:4140`).
- `MYRLET_ADMIN_TOKEN`: Hub Admin bearer token, required for Admin commands (never printed).
- `MYRLET_HOME`: data root; supplies the Worker credential for Worker/Owner commands and the control socket for execution-local commands.
- Exit codes: `0` success, `1` Hub/network/decode/IO error, `2` CLI usage or missing env.
