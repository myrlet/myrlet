# Myrlet CLI Reference

Executable: `myrlet`.

## Commands

| Command | Credential | Purpose |
| --- | --- | --- |
| `myrlet [--json] tasks list [--limit <n>]` | Owner or Admin | Bounded newest-first global Task summaries |
| `myrlet [--json] tasks show <id>` | Worker, Owner, or Admin | One Task: full for the Worker's claimed Task, Owner/Admin, or a one-hop summary for a directly related Task |
| `myrlet [--json] tasks tree <id>` | Worker, Owner, or Admin | Bounded ancestors/descendants for Owner/Admin; Worker access anchors to its claimed Task and returns one-hop related summaries |
| `myrlet [--json] workers list` | Owner or Admin | Enrolled Workers, tier, and approval |
| `myrlet [--json] workers show <id>` | Owner or Admin | One Worker, tier, approval, latest scheduling inventory, and claimable Task IDs |
| `myrlet [--json] events watch [--cursor <seq>] [--limit <n>]` | Owner or Admin | NDJSON snapshots and SSE invalidation hints |
| `myrlet [--json] tasks submit --idempotency-key <key> --title <t> --prompt <p>` | Owner or Admin | Submit inline; add `--parent-task-id`, `--depends-on`, `--capability`, `--preferred-executor-id` |
| `myrlet [--json] tasks submit --file <def.json> --idempotency-key <key>` | Owner or Admin | Submit from a full `TaskDefinition` |
| `myrlet [--json] tasks import --file <bundle> --idempotency-key <key>` | Owner or Admin | Atomically submit up to 100 Tasks from a Bundle |
| `myrlet [--json] tasks update <id> [--depends-on <id>…] [--title <t>]` | Owner or Admin | Edit any field of an unclaimed Task |
| `myrlet [--json] tasks cancel <id> [--reason <t>]` | Owner or Admin | Cancel a non-terminal Task |
| `myrlet [--json] tasks finish <id>` | Owner or Admin | Finish a coordination-only Task that was never claimed |
| `myrlet done <task-id>` | local socket | Harness finished its work; requests Result sync and Finish |
| `myrlet result check <task-id>` | local socket | Advisory Markdown feedback; never blocks |
| `myrlet result sync <task-id>` | local socket | Reconcile the Hub Result copy now |
| `myrlet result status <task-id>` | local socket | Compare local and Hub copies without writing |
| `myrlet [--json] workers enroll [--ttl-seconds <n>]` | Admin | Operator bootstrap: issue a one-time pairing code |
| `myrlet [--json] workers rotate <id>` / `workers revoke <id>` | Admin | Operator credential administration |
| `myrlet [--json] workers approve <id>` | Admin | Admit a pending Worker to scheduling; repeating it succeeds |
| `myrlet [--json] workers permission set <id> --tier worker\|owner` | Admin | Set the server-stored permission tier; never creates a credential or Agent identity |
| `myrlet [--json] policy show` | Owner or Admin | Read the Worker-approval policy |
| `myrlet [--json] policy set [--auto-approve <bool>]` | Admin | Enable/disable automatic approval |

`--json` may appear before or after the subcommand. Diagnostics write to `stderr`; structured output writes to `stdout`.

## Credentials and Tiers

The CLI presents the credential the command needs and never selects or infers a tier; the Hub decides.

- Admin commands (`workers enroll/rotate/revoke/approve`, `workers permission set`, `policy set`) require `MYRLET_ADMIN_TOKEN`. They never fall back to a Worker credential.
- Worker and Owner commands use the Hub-issued Worker credential at `$MYRLET_HOME/worker/credentials.json` when no Admin token is set. A `worker`-tier credential is limited to its claimed Task and one-hop related summaries; an `owner`-tier credential adds global reads and Task coordination under the Task ownership rules.
- With `MYRLET_ADMIN_TOKEN` set, every command uses the Admin credential. The Admin principal cannot impersonate Worker execution operations.
- A valid credential with an insufficient tier or Task authority receives `403 Forbidden` naming the required and current tiers; an invalid or missing credential receives `401`. A Task outside a Worker's visibility boundary reads as `404`.

`tasks show` returns the full record when the caller may read it in full, and a limited summary (`task: null`, populated `summary`) when a Worker reads a directly related Task. Task writes require authority on the Task (ownership of the Task or an ancestor); the CLI never decides whether the write is allowed and always lets the Hub answer. A related list reports `relatedTruncated: true` when a Task has more direct relatives than the bounded page shows. Owner/Admin read Tool Call bodies through `GET /v1/tasks/{id}/tool-calls?after=<seq>&limit=<n>`.

## Task Ownership

A Worker may manage a Task only if it owns that Task or owns an ancestor of it. A Task submitted with a Worker credential is owned by that Worker; an Admin-submitted Task has no owner. Any owner-tier Worker may take ownership with `POST /v1/tasks/{id}/owner`, which emits `task.owner_changed`. The executing Worker gains no authority from its claim.

## Worker Trust

The Hub defaults to requiring Worker approval. A newly paired Worker is `pending`: it can connect, present inventory, and read, but cannot claim until an Admin runs `workers approve`. Approval applies to later Pair decisions and never acts retroactively on an existing Worker or a committed claim. The policy is editable through the Hub API (`GET`/`PATCH /v1/settings/security-trust`), the Web Settings **Security & Trust** group, and the Admin-only `myrlet policy show` / `myrlet policy set [--auto-approve <bool>]` commands.

## Execution-local Commands

`done`, `result check`, `result sync`, and `result status` take **no Hub credential**. They write one JSON request to `$MYRLET_HOME/worker/control.sock` and print a `LocalReply` that separates `localReceipt` from `hubConfirmed`. A Task ID this Worker never registered is rejected locally.

## Environment & Exit Codes

- `MYRLET_HUB_URL`: Hub base URL (default `http://127.0.0.1:4140`).
- `MYRLET_ADMIN_TOKEN`: Hub Admin bearer token, required for Admin commands (never printed).
- `MYRLET_HOME`: data root; supplies the Worker credential for Worker/Owner commands and the control socket for execution-local commands.
- Exit codes: `0` success, `1` Hub/network/decode/IO error, `2` CLI usage or missing env.
