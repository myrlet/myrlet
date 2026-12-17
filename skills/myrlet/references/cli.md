# Myrlet CLI Reference

Executable: `myrlet`.

This is the authoritative reference for exact CLI syntax and behavior. The [Myrlet agent skill](../SKILL.md) and the public [Guides](https://github.com/myrlet/myrlet/blob/main/docs/guides/getting-started.md) show task-oriented examples and link here instead of restating the full surface. Authorization semantics remain owned by [Authorization](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#principals-and-permission-tiers); this file records which credential each command needs.

## Grammar

```text
myrlet [--json] <command> [<target>] [<argument>...] [--flag <value>...]
```

- Every command is **one English word**. `list <kind>`, `create task`, `create message`, `check config` and `import worker` take a literal second word. There are no other subcommands and no hyphenated command names.
- A **target** names what the command acts on. A bare target is a Task ID. Other resources use a typed locator:

| Locator | Resource |
| --- | --- |
| `<task-id>` | A Task (`16-character ID`). |
| `message:<id>` | One Inbox message (`msg_` and 32 lowercase hexadecimal digits). |
| `worker:<worker-id>` | A Worker (`16-character ID`). |
| `space:<space-id>` | A [Space](https://github.com/myrlet/myrlet/blob/main/docs/architecture/spaces.md). |
| `prompt:hub`, `prompt:space:<space-id>`, `prompt:worker:<worker-id>` | The one optional [scoped Prompt](https://github.com/myrlet/myrlet/blob/main/docs/architecture/context.md#scoped-prompts) of a scope; the part after `prompt:` is the Prompt ID. |
| `capability:<name>` | One entry of the Hub capability list. |
| `schedule:<id>` | One standalone Schedule (`16-character ID`). |
| `credential:<credential-id>` | One issued Admin CLI credential (`adm_…`). |
| `policy` | The Hub Worker approval policy. |
| `webtoken` | The shared randomly generated Web Admin Token. |
| `password` | The shared operator-chosen Web login passphrase. |

- `list` takes a plural kind: `tasks`, `messages`, `workers`, `spaces`, `prompts`, `capabilities`, `schedules`, or `credentials`.
- `check` takes the literal target `config`. `import` takes the optional literal target `worker`; without it, `import --file <bundle>` imports a Task Bundle.
- `--json` may appear anywhere a flag is accepted. Results write to `stdout`; diagnostics write to `stderr`. Under `--json`, most commands write a single result object to `stdout` and, on failure, a structured error object as the final `stderr` line. One command-specific shape is intentional: `watch` streams one JSON object per line on `stdout`. `--help` (or `-h`) prints the command list, or one command's usage and flags when it follows that command.
- `--local` selects Hub Local Root for the commands marked **Local Root**. It connects only to `$MYRLET_HOME/hub/admin.sock`, ignores `MYRLET_HUB_URL` and `MYRLET_ADMIN_TOKEN`, and never falls back to HTTP; the Hub accepts it only from the OS administrator. `--local` on any other command is a usage error.
- Syntax errors are usage errors (exit `2`): an unknown command or flag (with a suggestion when one is close), a missing or repeated single-value flag, conflicting flags such as a value flag and its `--clear-…` counterpart, and a flag that does not apply to the selected target (for example `update space:<id> --title`). `--title`, `--prompt`, `--message`, and `--reason` accept values that begin with `-`.
- Routine commands are non-interactive. `create password` and `rotate password` are the exception: they read the passphrase twice from a controlling terminal with echo disabled, never accept it as a command argument, and change nothing on a mismatch, interrupted read, or absent terminal. `--idempotency-key` is optional on Task and Inbox create mutations; when omitted the CLI generates a fresh key. Supply an explicit key when you may retry the same request after a lost response.

## Resource management

| Command | Credential | Purpose |
| --- | --- | --- |
| `myrlet list tasks [--status <s>] [--parent-task-id <id>] [--space <id>] [--claimed-worker-id <worker-id>] [--owner-worker-id <worker-id>] [--limit <n>] [--cursor <c>]` | Worker, Owner, or Admin | Task summaries, newest-first. Owner/Admin see every Task; a Worker sees only Tasks in Spaces it may read. Filters combine with `AND`, `--cursor` continues from a prior page's `nextCursor`. `--status` takes one of the nine execution statuses (`draft`, `held`, `queued`, `starting`, `running`, `idle`, `closing`, `finished`, `cancelled`), so a filtered list never contains a coordination Task |
| `myrlet list workers` | Owner or Admin | Enrolled Workers, tier, approval, and scheduling inventory |
| `myrlet list spaces` | Worker, Owner, or Admin | The Space catalog, id-ordered. Owner/Admin see every Space; a Worker sees only Spaces where it holds `read` or higher (`general` for an approved Worker) |
| `myrlet list prompts` | Owner or Admin | Configured scoped Prompts: `id`, `name`, byte length, `isDefault`, timestamps. A fresh Hub starts with an editable default Hub Prompt; new Spaces and Workers are empty |
| `myrlet list capabilities` | Any authenticated tier | The Hub's Admin-managed capability list |
| `myrlet list credentials [--local]` | Admin, or Local Root with `--local` | Issued per-device Admin CLI credentials; token material is never shown |
| `myrlet list schedules` | Owner or Admin | Standalone Schedules: `id`, `name`, `enabled`, next trigger, repeat interval, and creator provenance. A Worker-tier credential receives a tier denial |
| `myrlet show <task-id>` | Worker, Owner, or Admin | One Task: full for Owner/Admin, the claiming Worker, or a Worker with `read` on the Task's Space; otherwise the Task is concealed as `404` |
| `myrlet download <task-id> <artifact-id> --output <path>` | Worker, Owner, or Admin | Download one confirmed Artifact. Reads the confirmed metadata from Task detail, streams the bytes to a temporary file beside `<path>`, verifies the confirmed byte count and SHA-256, then publishes atomically without overwriting an existing destination. `--json` prints a compact `taskId`, `artifactId`, `output`, `sizeBytes`, and `sha256` receipt; Artifact bytes never go to stdout. The caller must have full Task read visibility (`read` on the Task's Space, its claim, or Owner/Admin) |
| `myrlet show worker:<id>` | Owner or Admin | One Worker, tier, approval, scheduling inventory (with derived `unknownCapabilities`), and, for Admin, claimable Task IDs |
| `myrlet show space:<id>` | Worker, Owner, or Admin | One Space. A Worker needs `read` on the Space; otherwise `404` |
| `myrlet show space:<id> --grants` | Owner or Admin | Explicit Worker grants for one Space, Worker-ID ordered: `spaceId`, `workerId`, `level`, timestamps |
| `myrlet show prompt:<scope>` | Owner or Admin | One Prompt; prints its Markdown text, or the full record including `isDefault` with `--json` |
| `myrlet show policy` | Owner or Admin | The Worker approval policy |
| `myrlet list messages [--limit <n>] [--cursor <c>]` | Worker, Owner or Admin | Newest first. Default 20, maximum 50. The 2 MiB page bound can return fewer messages. Follow `nextCursor` until null. Admin sees all, senders see only their currently authorized messages. |
| `myrlet show message:<id>` | Sender or Admin | Read one message without changing the shared marker. |
| `myrlet create message --message <text> [--task-id <id>] [--idempotency-key <key>]` | Worker or Owner | Send nonblank Markdown up to 64 KiB. Ordinary Workers must name their own claimed Task. Owners may omit the Task. |
| `myrlet update message:<id> --read \| --unread [--idempotency-key <key>]` | Admin | Set or clear the shared operator read marker. Inbox messages are immutable after creation; content cannot be replaced or appended. |
| `myrlet create space:<id> --name <name>` | Admin | Create a Space; a duplicate id is a conflict |
| `myrlet create capability:<name> --description <text>` | Admin | Add a capability name to the list |
| `myrlet create task --title <t> [--prompt <p>] [--space <id>] [--idempotency-key <key>]` | Owner or Admin | Capture a manual draft. Automatic release lives only in standalone Schedules (`create schedule --name <name> --file <definition.json> --next-trigger-at-ms <ms> [--repeat-every-seconds <n>] [--disabled]`). Prints a `TaskReceipt` (`id`, `status`, `ownerWorkerId`) |
| `myrlet create schedule --name <name> --file <definition.json> --next-trigger-at-ms <ms> [--repeat-every-seconds <n>] [--disabled] [--idempotency-key <key>]` | Owner-tier Worker or Admin | Create one standalone Schedule with a TaskDefinition template. Each due occurrence creates one normal Task and records occurrence identity so duplicate trigger recovery cannot create a second Task. `--repeat-every-seconds` advances to the first whole interval after now; one-shot Schedules clear their trigger after creation |
| `myrlet create webtoken --local` | Local Root | Create the initial Web Admin Token; prints it once |
| `myrlet create password --local` | Local Root | Create the initial Web login passphrase; prompts twice with echo disabled and prints no secret |
| `myrlet create credential --local` | Local Root | Issue one new per-device Admin CLI credential and print it once; never persisted by the Hub in plaintext |
| `myrlet update <task-id> [--title <t>] [--prompt <p>] [--space <id>] [--depends-on <id>…] [--depends-on-idle <id>…] [--capability <name>…] [--clear-capabilities] [--preferred-worker-id <worker-id>] [--clear-preferred-worker] [--preferred-role <r>] [--clear-preferred-role] [--preferred-executor-kind claude\|codex\|pi\|process] [--clear-preferred-executor-kind] [--completion-policy auto\|manual] [--file <update.json>] [--idempotency-key <key>]` | Owner or Admin | Edit an unclaimed Task. Task scheduling fields were removed; use a standalone Schedule. Otherwise omitted fields stay unchanged. `--space` must reference an existing Space. `--depends-on` replaces the dependency list with `finished`-condition edges; `--depends-on-idle` replaces it with `idle`-condition edges; passing both combines the two sets. Each dependency is `{ taskId, condition }` and must stay a same-Space execution sibling. `--capability` replaces `requiredCapabilities` and `--clear-capabilities` empties it; the `--preferred-*` flags set a soft preference and their `--clear-preferred-*` counterparts clear it (`null`). A value flag and its `--clear-…` flag conflict, and at least one option is required. `--file` takes a `PendingTaskUpdate` JSON object of fields to change; a flag overrides the same field from the file. The CLI sends one `PATCH` and the Hub merges it, including individual `routing` and `execution` fields. Prints a `TaskReceipt`. Never editable: `kind`, `parentTaskId`, `sourceTaskId`, `clientRef` |
| `myrlet update schedule:<id> [--name <name>] [--schedule-file <definition.json>] [--next-trigger-at-ms <ms> \| --clear-next-trigger] [--repeat-every-seconds <n> \| --clear-interval] [--schedule-enabled <bool>] [--idempotency-key <key>]` | Owner-tier Worker or Admin | Edit, retime, pause (`--schedule-enabled false`), or resume (`--schedule-enabled true`) a standalone Schedule. Omitted fields stay unchanged; clearing removes the trigger or interval |
| `myrlet update worker:<id> [--permission-tier worker\|owner] [--name <t>] [--role <r>]...` | Admin | Set any present Worker attribute; never creates a credential or Agent identity |
| `myrlet update space:<id> --name <name>` | Admin | Rename a Space |
| `myrlet update space:<id> --grant-worker <worker-id> --access read\|collaborate` | Admin | Create or change one explicit Worker grant on a non-`general` Space; the same level is an idempotent read. `general` cannot be overridden |
| `myrlet update space:<id> --revoke-worker <worker-id>` | Admin | Revoke one explicit Worker grant on a non-`general` Space; an absent grant is `404` |
| `myrlet update prompt:<scope> --file <path>` | Admin | Create or replace the scope's one Prompt from a UTF-8 Markdown file; the Space or Worker must exist |
| `myrlet update policy --auto-approve <bool>` | Admin | Enable or disable automatic Worker approval |
| `myrlet delete space:<id>` | Admin | Delete an unreferenced Space, its grants, and its Prompt; `general` and referenced Spaces are protected |
| `myrlet delete prompt:<scope>` | Admin | Delete the scope's Prompt; an unconfigured Prompt is `404` |
| `myrlet delete capability:<name>` | Admin | Remove a capability name; fails while a non-terminal Task still requires it |
| `myrlet delete schedule:<id>` | Owner-tier Worker or Admin | Remove one standalone Schedule |

`create` applies only to resources that are created with their own identity. A scope's Prompt slot already exists with the scope, so `update prompt:…` both creates and replaces it, and `create prompt:…` is a usage error.

## Task coordination

| Command | Credential | Purpose |
| --- | --- | --- |
| `myrlet submit [--idempotency-key <key>] --title <t> --prompt <p> [--parent-task-id <id>] [--source-task-id <id>] [--space <id>] [--depends-on <id>]... [--depends-on-idle <id>]... [--tag <tag>]... [--capability <name>]... [--input <json>] [--expected-output <json>] [--ref <string>]... [--preferred-worker-id <worker-id>] [--preferred-role <role>] [--preferred-executor-kind claude\|codex\|pi\|process] [--preferred-model <model>] [--timeout-seconds <n>] [--completion-policy auto\|manual]` | Owner or Admin | Submit inline; `--space` defaults to `general`. `--depends-on` declares a `finished`-condition sibling dependency; `--depends-on-idle` declares an `idle`-condition sibling dependency (satisfied by a durable idle Round or Finish). `--capability` names come from the Hub capability list, `--input`/`--expected-output` take JSON values, and the `--preferred-*` flags set soft routing preferences. Omit `--preferred-model` for the Harness default; an explicit value passes through verbatim. Prints the `TaskReceipt` and `eligible` |
| `myrlet submit --file <def.json> [--idempotency-key <key>]` | Owner or Admin | Submit from a full `TaskDefinition`; `"kind": "coordination"` creates a [coordination group](https://github.com/myrlet/myrlet/blob/main/docs/architecture/task-model.md#coordination-only-parents) |
| `myrlet import --file <bundle> [--idempotency-key <key>]` | Owner or Admin | Atomically submit up to 100 Tasks from a Bundle; prints receipts in input order |
| `myrlet trigger <task-id> [--idempotency-key <key>]` | Owner or Admin | Manually release an existing `draft` Task under the same Task ID. Validates the complete definition and applies the ordinary readiness rule (`queued` when every dependency condition is satisfied, otherwise `held`). Prints `taskId` and `status`. A non-draft, terminal, or already released Task is a conflict; an incomplete definition is invalid input and leaves the draft unchanged |
| `myrlet retry <task-id> [--idempotency-key <key>]` | Owner or Admin | Business retry of an execution Task: submit a **new** Task with the same definition and `sourceTaskId` = `<task-id>`; never cancels or replaces the source |
| `myrlet cancel <task-id> [--reason <t>] [--idempotency-key <key>]` | Owner or Admin | Cancel a non-terminal execution Task; a coordination group answers `409 InvalidTransition` |
| `myrlet take <task-id> [--idempotency-key <key>]` | Owner or Admin | Take ownership of a Task; emits `task.owner_changed` |
| `myrlet tree <task-id> [--direction ancestors\|descendants] [--max-depth <n>] [--limit <n>]` | Worker, Owner, or Admin | Bounded ancestors/descendants for Owner/Admin; Worker access anchors to its claimed Task or a readable Space Task and returns one-hop related summaries filtered to readable Spaces |
| `myrlet activity <task-id> [--after <seq>] [--limit <n>]` | Worker, Owner, or Admin | The Task's best-effort Activity timeline in `seq` order (gaps are normal); the claiming Worker for its own Task, Owner/Admin for any Task |
| `myrlet rounds <task-id> [--after <number>] [--limit <n>]` | Worker, Owner, or Admin | Ascending page of durable Round summaries (default 20, maximum 100), each with `taskId`, `number`, `startedAtMs`, `endedAtMs`, `reason`, `requestId`, `usage`, `completedSteps`, `knownSteps`, `hasResult`; `nextAfter` resumes the page. Reads are bounded by the credential's Task visibility |
| `myrlet show <task-id> --round <n>` | Worker, Owner, or Admin | One Round: its summary plus the latest Round-local `progress` and optional Round `result` |
| `myrlet activity <task-id>` | Worker, Owner, or Admin | The Task's Activity timeline (combine with `--after`/`--limit`). Activity is not filtered by Round. |
| `myrlet eligibility <task-id>` | Worker, Owner, or Admin | Whether a Task is claimable right now and which unfinished prerequisites block it |
| `myrlet append <task-id> --message <text> [--request-id <id>] [--after-round <n>] [--wait] [--timeout <seconds>]` | Owner, Admin, or Worker with `collaborate` on the Task's Space | Send a Harness-native FollowUp to a live `running` or `idle` Task; this is the only Append behavior and there is no steering mode. An actionable Idle input starts the next Round in the same live execution. `--after-round <n>` is a compare-and-act guard applied only at the serialized Worker boundary when `<n>` matches the open Round while running or the last settled Round while idle; a mismatch is `rejected (roundMismatch)`. Prints `outcome`, `reason`, and `roundNumber`/`startsRound`, and exits 1 unless `accepted`. `accepted` never means consumed, and an accepted Idle input never predicts a start: correlate the actual new Round through its `requestId` (e.g. `show <task-id> --round <n>`), never from a previous Idle. Active FollowUp requires Pi; Claude and Codex accept the next prompt only when actionable Idle. The CLI retries only proven non-delivery outcomes (`controlBusy`, `workerOffline`, HTTP 503) for a short bounded window with the same `requestId` and body; `uncertain`, `replyTimeout`, `connectionChanged`, `nativeDeliveryUnknown`, and permanent outcomes (including `supersededByInterrupt`) are never retried automatically. `--wait` never replays the message. It correlates exactly one accepted input with the Round that actually settles it: with `startsRound: true` it requires the anticipated Round to carry the exact `requestId` and to end; a different request that started that Round is `rejected`; a durable `lastRejectedRequestId` match is `rejected`; a terminal Task that never settled it is `terminal` unless it still holds a protected claim and may yet report the accepted work; and a previous Idle never satisfies it. With `startsRound: false` it waits for the exact returned active Round to settle. The bounded wait (`--timeout`, default 300 s) prints one `outcome` object (`settled`, `rejected`, `terminal`, `unavailable`, `uncertain`, `timeout`) and exits 0 only on `settled`, 8 on `timeout`, 1 otherwise. Inspect an uncertain outcome before retrying. The live driver deduplicates the most recent 128 request IDs. Never replay outside this window. |
| `myrlet pause <task-id> [--request-id <id>]` | Owner, Admin, or Worker with `collaborate` on the Task's Space | Session-preserving Interrupt of the active native turn (`operation: interrupt`). An already-idle Task is an idempotent success; the Task stays live idle and resumes with `append`. Resolves a pending Interrupt barrier for later Appends: a non-accepted Interrupt fails blocked Appends with `interruptFailed`; an accepted Interrupt rejects overridden waiting Appends with `supersededByInterrupt` (never auto-retried). Prints `outcome`, optional `reason`, `roundNumber`, and `startsRound` |
| `myrlet close <task-id> [--request-id <id>]` | Owner, Admin, or Worker with `collaborate` on the Task's Space | Gracefully close a live `starting`/`running`/`idle` interactive execution under either completion policy, using the same request correlation as Append. The Task enters `closing`: it drains previously accepted work (including a pending accepted prompt) and accepts no new input, then the Worker settles any open Round and finishes. Prints `outcome` and optional `reason` (no `delivery`); exits 1 unless `accepted`. Accepted means the drain request was latched, not Finish. Retry `uncertain` with the same `--request-id`; never automatically retry. No execution-local self-close command |
| `myrlet watch [<task-id>...] [--timeout <seconds>] [--limit <n>] [--until idle|settled|inbox|any] [--round <n>] [--after <cursor>]` | Owner or Admin | Follow the global Snapshot and event stream, or wait until any named Task or any visible non-archived fleet Task is terminal, is actionable idle (`--until idle`), settles a new Round after the wait starts (`--until settled`), or has the named Round durably settled (`--round <n>`); with no Task IDs, `--until inbox` waits for a new visible Inbox message and `--until any` wakes on either a fleet Round settlement or an Inbox message (`--after <cursor>` resumes from an Inbox cursor). The full operator Inbox requires Admin credentials (see [Watch](#watch)) |
| `myrlet stats` | Owner or Admin | Read-only Hub operations overview: online/offline/pending Workers, execution Task counts for all nine statuses, and the queued backlog |

## Worker setup

Worker-local setup commands run before the daemon starts. They use `MYRLET_HOME` but never the Worker control socket.

| Command | Credential | Purpose |
| --- | --- | --- |
| `myrlet check config` | None | Validate `$MYRLET_HOME/worker/worker.yaml` with the Worker startup schema and rules. Read-only and offline: no credential read, Instance Lock, binary resolution, or Hub call. The daemon reads the same file once at startup, so restart the Worker to apply a change |
| `myrlet pair [--hub-url <url>] [--worker-id <worker-id>]` | None; enrollment code on stdin | Redeem a one-time code and write `$MYRLET_HOME/worker/credentials.json` (`0600`) atomically. An existing `worker.yaml` supplies the default Hub URL and private CA; `--hub-url` is required when it is absent. The Worker Instance Lock refuses the write while the daemon runs |
| `myrlet import worker --file <path>` | None | Bind the issued Worker credential to the Hub in `worker.yaml` (or the CLI Hub URL if unconfigured) and store it atomically at `$MYRLET_HOME/worker/credentials.json` (`0600`). The Worker Instance Lock refuses the write while the daemon runs |
| `myrlet import worker --stdin` | None | Read the credential document from standard input with the same validation, locking, permissions, and output as `--file` |

## Execution

These commands run inside a Harness started by a Worker. They take **no Hub credential**: each writes one JSON request to `$MYRLET_HOME/worker/control.sock` and reads one `LocalReply` that separates `localReceipt` from `hubConfirmed`. A Task ID this Worker never registered is rejected locally. The control-socket rule is owned by [Worker protocol — Worker local state, control socket, and shutdown](https://github.com/myrlet/myrlet/blob/main/docs/architecture/worker-protocol.md#worker-local-state-control-socket-and-shutdown).

| Command | Purpose |
| --- | --- |
| `myrlet context <task-id>` | The complete claim-captured Context: `# Hub`, `# Space`, `# Worker`, and `# Task` sections as Markdown, or the structured `context` object with `--json`. Works while the Hub is unreachable and after a Worker restart |
| `myrlet progress <task-id>` | Ask the Worker to reconcile the current open Round's `rounds/<number>/progress.json`; the Worker resolves the Round and the CLI supplies no path or body |
| `myrlet result <task-id>` | Reconcile the Task-wide `result.md` copy with the Hub now |
| `myrlet result <task-id> --check` | Advisory Markdown feedback on `result.md`; never blocks |
| `myrlet result <task-id> --status` | Compare local and Hub copies without writing |
| `myrlet attach <task-id> <path>` | Stage one local file and register it as an Artifact; a relative path is resolved against the Harness working directory |
| `myrlet detach <task-id> <artifact-id>` | Remove one pending or confirmed Artifact; affects only that Artifact |
| `myrlet link <task-id> <url> [--title <title>]` | Register one external HTTP(S) Link |
| `myrlet unlink <task-id> <link-id>` | Remove one Link |
| `myrlet done <task-id>` | Reports that the Harness finished its current work and requests Task Result reconciliation; it is not a Close command. The Worker settles the open Round and reports Finish only when it observes execution end |

`context` prints Prompt texts verbatim and never paginates or truncates. When the Worker cannot return the complete Context (unknown Task, missing snapshot, or a reply over the bound), it prints nothing on `stdout`, reports the reason as an ordinary error on `stderr` (a JSON error object with `--json`), and exits `1`. The other execution commands keep printing their `LocalReply`, including `localReceipt: false`, and exit `0`. Its format and budget are owned by [Scoped Prompts and Context](https://github.com/myrlet/myrlet/blob/main/docs/architecture/context.md#context).

`result <task-id>` reconciles the one Task-wide `result.md`, not a per-Round Result: append to or replace that file across Rounds and reconcile it with `myrlet result`. Each Round's Result is derived from its own final output and is read with `show <task-id> --round <n>`; it is never carried over from a previous Round. `attach` copies the file into the Worker's private Task staging directory, persists the pending intent, and returns `artifactId`. It rejects a missing path, a symlink, a non-regular file, an invalid display filename, or a file over the fixed Artifact bound. `deliverableOutcome` states the Hub result: `confirmed` (the Hub acknowledged the operation), `pending` (not yet acknowledged but still retryable, including while disconnected), or `rejected` (the Hub permanently refused it and the Worker discarded the local intent). `hubConfirmed` is true only for `confirmed`. `link` stores only the URL and optional title; Myrlet never fetches the resource. `detach` and `unlink` remove exactly one entry and leave the other Deliverable parts untouched. The complete operation, retention, and authorization rules are owned by [Deliverables](https://github.com/myrlet/myrlet/blob/main/docs/architecture/deliverables.md).

`progress <task-id>` asks the Worker to resolve the current open Round and reread `$MYRLET_HOME/worker/tasks/<task-id>/rounds/<number>/progress.json`, validate and normalize the whole report, and send it only if it changed. Progress is Round-local: a delayed write to an old Round's file can never be attributed to a later Round, so the Harness writes into the current Round's directory only. It never requests Finish. Keep one Progress snapshot per Round; append steps for additional work in that Round and retain completed steps and actual timestamps. No per-message segmentation or Progress-driven lifecycle, and no Task-level Progress aggregate. A local receipt alone does not confirm Hub storage: `hubConfirmed` is true only for the current normalized value with a known Hub acknowledgement, and a valid report awaiting delivery is pending and unconfirmed. On invalid input the `outcome` names the validation failure and the Worker makes no Hub write; if the socket is unavailable there is no local receipt at all. See [Worker protocol — Progress sync](https://github.com/myrlet/myrlet/blob/main/docs/architecture/worker-protocol.md#progress-sync).

## Administration

| Command | Credential | Purpose |
| --- | --- | --- |
| `myrlet login [--credential-id <id>]` | The issued Admin CLI credential itself | Store a per-device Admin CLI credential at `$MYRLET_HOME/credentials.json` (`0600`). The secret is issued once by an authenticated Admin (`POST /v1/admin/credentials`, the Web Admin dialog, or Local Root `create credential --local`), read from standard input (one line, never a command argument; no echo on a TTY), validated against the configured Hub before writing, and bound to its origin. `--credential-id` is optional when the Hub list identifies the bearer. With `--json`, `stdout` carries exactly one object (`hubOrigin`, `credentialId`) on success; the secret is never rendered |
| `myrlet logout` | None | Clear the local Admin credential file; does not revoke the server-side credential |
| `myrlet whoami` | None | Show the stored Admin credential's Hub origin and credential ID without sending it |
| `myrlet enroll [--ttl-seconds <n>] [--suggested-worker-id <worker-id>]` | Admin | Operator bootstrap: issue a one-time pairing code; `--suggested-worker-id` supplies a default Worker ID when pairing omits one |
| `myrlet approve worker:<id>` | Admin | Admit a pending Worker to scheduling; repeating it succeeds |
| `myrlet rotate worker:<id>` | Admin | Rotate a Worker credential |
| `myrlet rotate webtoken [--local]` | Admin CLI credential, or Local Root with `--local` | Replace the shared Web login credential with a fresh random Web Admin Token; prints the new token once and signs out every browser session |
| `myrlet rotate password --local` | Local Root | Replace the shared Web login credential with a passphrase; prompts twice with echo disabled and signs out every browser session |
| `myrlet revoke worker:<id>` | Admin | Revoke a Worker credential |
| `myrlet revoke credential:<credential-id> [--local]` | Admin, or Local Root with `--local` | Revoke one Admin CLI credential; remote self-revocation is refused |
| `myrlet revoke --all --local` | Local Root | Revoke every remote Admin credential, clear the shared Web login credential and all browser sessions |

## Watch

`myrlet watch` has three modes. With no positional target and no wait condition it follows the live invalidations. With one or more bare Task IDs it waits for a named Task. With no Task IDs and an explicit `--until` or `--round <n>` condition it waits on the visible fleet or Inbox instead of a list frozen at start.

### Global event stream (no targets)

Without a target, subscribe to live hints and print a fresh Snapshot on every connection. In `--json` mode each line contains `type` and the corresponding `snapshot` or `event`. Missed signals are not replayed. `--limit` counts events across connections. Zero prints one Snapshot and exits. While streaming, a transient failure opening the stream, reading the Snapshot or receiving events causes a reconnect with bounded backoff. Each new connection starts with a fresh Snapshot. Stop with Ctrl-C. Exit 0 on reaching the limit, 1 on fatal errors and 2 on invalid usage.

### Targeted wait (one or more Task IDs)

```sh
myrlet --json watch ABCDEFGHJKMNPQRS ABCDEFGHJKMNPQRT --timeout 600
```

One background call waits until **any** named Task is terminal, then prints exactly one decision object and exits. An execution Task is terminal at `finished` or `cancelled`; a coordination group counts when its derived status is `finished`. A target already terminal on entry returns after the first read. By default a targeted wait is terminal-only: it never returns on Progress, Activity, or a non-terminal status change other than the explicitly requested condition. `--until idle` returns when a Task is actionable idle (status `idle` with a usable live control channel); `--until settled` returns after that Task settles a Round newer than the baseline observed when the wait began; `--round <n>` returns only when that exact Round carries an end time; an open Round never satisfies it, and a terminal Task that can no longer settle or start it ends the wait as `unavailable` with exit 1 rather than waiting for the deadline. A `cancelled` Task that still holds a protected claim is not yet unable: work accepted before cancellation may still be reported and settled, so the Round wait stays bounded instead of ending early; once the claim is released the Round can no longer change. The Owner reviews the returned Tasks with `show` and re-arms with only `remaining`.

- **Output.** Targeted JSON mode is silent while waiting: no Snapshot line and no event line is ever printed. On a normal wake it prints one compact object:
  `{"outcome":"terminal","terminal":[{"id":"ABCDEFGHJKMNPQRS","kind":"execution","status":"finished"}],"remaining":["ABCDEFGHJKMNPQRT"]}`.
  On timeout it prints `{"outcome":"timeout","terminal":[],"remaining":["ABCDEFGHJKMNPQRS","ABCDEFGHJKMNPQRT"]}`. For `--until idle` the outcome is `idle`; for `--until settled` and `--round <n>` it is `round` and each entry is `{"id":"ABCDEFGHJKMNPQRS","round":2}`. `terminal` and `remaining` both keep the argument order; `remaining` holds every requested ID not observed to reach the condition. Results, Activity, Deliverables, and archives are fetched separately. Without `--json` the same decision prints as `outcome:`, `terminal:`, and `remaining:` lines.
- **Verification.** Poll each target once per second: `GET /v1/tasks/{id}` for a terminal, idle, or settlement wait, or `GET /v1/tasks/{id}/rounds/{number}` for a Round wait. Use the full or one-hop state. No global list, Snapshot or event stream is used. A transient failure on one target leaves it outstanding while polling continues for the others. If every read fails transiently, retry with bounded backoff. Only an observed terminal state counts; a missing or forbidden target is fatal. At most 64 Task IDs are accepted, and a polling round keeps at most 8 target reads in flight; each read remains bounded by one second and the whole-command deadline.
- **Timeout.** `--timeout <seconds>` (1 to 86400) applies to all reads and delays. A confirmed terminal target takes precedence over a timeout on a later target.
- **Exit codes.** `0` when at least one target reaches the requested condition (terminal including `cancelled`, actionable idle, or a settled Round); `8` when an explicit `--timeout` is reached, with the timeout decision on `stdout`; `1` for a fatal Hub, network, decode, or I/O error, or when the condition can no longer occur (`outcome: unavailable`); `2` for CLI usage. A timeout is not an error line on `stderr`.
- **Usage.** At least one bare `<task-id>` selects targeted mode; no Task ID with a wait condition selects fleet or Inbox mode; `--until inbox` and `--until any` accept no Task IDs; `--after` applies only to them and must be an issued Inbox cursor; `--timeout` without a Task ID or wait condition, `--limit` outside the global stream, more than 64 targets, a repeated target, or a non-Task locator is a usage error. Stopping by signal behaves as in the global stream.

### Fleet and Inbox waits (no Task IDs)

```sh
myrlet --json watch --until idle --timeout 600
myrlet --json watch --until settled --timeout 600
myrlet --json watch --round 2 --timeout 600
myrlet --json watch --until inbox --timeout 600
myrlet --json watch --until any --after <cursor> --timeout 600
```

One background call waits on the visible non-archived fleet or Inbox and exits with one decision object when the condition is reached. The Task and Inbox sets are read fresh on every poll, so Tasks created or changing after the wait starts are included without naming them up front. `--until idle` wakes when any visible Task is actionable idle (status `idle` with a usable live control channel from current-connection freshness data). `--until settled` establishes each visible Task's `rounds.settled` baseline on the first successful fleet read and wakes when an existing Task settles a newer Round or a newly visible Task already has one; already settled Rounds are not a wake-up. `--round <n>` wakes when any visible Task's exact Round `n` carries an end time.

`--until inbox` walks visible Inbox pages through `GET /v1/inbox` from newest until the cursor or the Inbox end and wakes when a message newer than the cursor exists, collecting every newer message across pages. `--after <cursor>` supplies the opaque `createdAtMs:messageId` cursor returned as `inboxCursor` by an earlier decision; without it the first successful read establishes the newest visible message as the baseline, so existing messages do not wake the wait. Inbox message creation emits the post-commit `inbox.changed` invalidation on the existing event stream ([Hub API](https://github.com/myrlet/myrlet/blob/main/docs/architecture/hub-api.md#operator-inbox)); the wait uses authoritative Inbox reads and does not depend on SSE delivery. The full operator Inbox, and therefore watching messages from Workers, requires Admin credentials: per [Authorization](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#inbox-authority), Admin alone reads the entire Inbox and receives its invalidations, while an Owner-tier stream only sees its own sent messages. `--until inbox` and the Inbox side of `--until any` are therefore Admin/operator waits, not an Owner-tier Worker capability; with an Owner-tier credential, `--until any` observes only fleet Round settlements.

`--until any` combines the fleet settlement wait and the Inbox wait in one call: it establishes the fleet `rounds.settled` baseline and the Inbox cursor baseline (or `--after` cursor), then wakes on a new Round settlement of any visible Task, a new visible Inbox message, or both. It accepts no Task IDs.

- **Verification.** Poll visible Task summaries once per second through paginated `GET /v1/tasks` (`archived=exclude`) and walk the visible Inbox pages through `GET /v1/inbox` from newest toward the cursor; each HTTP page read is bounded by one second and pagination progress is preserved across retries. Never rely on the event stream, and never act on a summary alone: before returning a match, re-read each Task candidate authoritatively with `GET /v1/tasks/{id}` for idle or settlement, or `GET /v1/tasks/{id}/rounds/{number}` for a Round. A transient fleet, Inbox, or candidate read failure is retried with bounded backoff and never invents a match. Candidate re-reads keep at most 8 requests in flight.
- **Output.** Fleet and Inbox modes print the same single compact decision object and have no fixed target list: `remaining` is `[]` on both a match and a timeout. `terminal` lists every Task observed to match in that polling round, in the fleet read order. `--until inbox` uses outcome `inbox`; `--until any` uses outcome `any`. An Inbox match adds `messages` entries `{"id":"msg_…","senderWorkerId":"…","taskId":null,"createdAtMs":…}` (Markdown and read state are read separately with `show message:<id>`) and sets `inboxCursor` to the newest matched message's cursor. `inboxCursor` is also included when no message matched but the wait has a baseline or resume cursor (including on timeout), so the next `--after` resumes without a gap; `messages` is omitted when no Inbox message matched, and both fields are omitted when no cursor is known. On timeout with `--timeout` it prints `{"outcome":"timeout","terminal":[],"remaining":[]}` plus `inboxCursor` when known, and exits `8`. Results, Activity, Deliverables, and archives are fetched separately after the wake.
- **Exit codes.** The same `0`, `1`, `2`, and `8` rules apply as for a targeted wait.

### Observe a live manual execution

`starting`, `running`, `idle`, and `closing` are first-class Task statuses; `idle` is the durable boundary between Rounds and retains the claim and Slot. A `show` read also carries `workerOnline` (current connectivity) and `controlAvailable` (whether the Hub can prove a usable live native control channel from current-connection freshness data). To wait for a live `manual` Task to become actionable idle before `append`, use `myrlet --json watch <task-id> --until idle`; `controlAvailable` must be true for the idle to count. `controlAvailable` is freshness data, never a business state, and a stale sample never proves termination. Use `show <task-id> --round <n>`, `activity`, and the Task Result to decide, not the status alone. The observation and its attribution are owned by [Worker protocol — Live control freshness](https://github.com/myrlet/myrlet/blob/main/docs/architecture/worker-protocol.md#live-control-freshness).

## Credentials and Tiers

The CLI presents the credential the command needs and never selects or infers a tier; the Hub decides.

- Credential lookup order is: explicit `MYRLET_ADMIN_TOKEN`, a readable root-level `$MYRLET_HOME/credentials.json`, then `$MYRLET_HOME/worker/credentials.json` only when the root-level file is absent or unreadable. A readable but Hub-rejected or Hub-mismatched Admin credential fails closed; it never silently downgrades to Worker authority.
- Admin commands (`enroll`, `approve`, `rotate`, `revoke`, every `create`, `delete`, and `update` of a non-Task target, and `list credentials`) require an Admin credential. They never fall back to a Worker credential.
- A Worker or Owner Agent uses the Hub-issued Worker credential at `$MYRLET_HOME/worker/credentials.json`. The file binds the credential to the Hub origin it was paired or imported for; the CLI refuses to send it when `MYRLET_HUB_URL` names another origin. A `worker`-tier credential reads its claimed Task and Tasks in Spaces it may access (`general` grants `collaborate` to every approved Worker; other Spaces require an explicit grant). It claims and controls another live Task only with `collaborate` (`read` admits visibility only). An `owner`-tier credential adds global reads and Task coordination under the Task ownership rules; Space grants do not restrict Owner/Admin global reads or broaden Task-management authority.
- `myrlet login` stores a per-device Admin CLI credential issued once by an authenticated Admin operation (`POST /v1/admin/credentials` or the Web Admin dialog) or Local Root `create credential --local`; the secret is read from stdin, never an argument, validated against the configured Hub, and stored with the canonical Hub origin and credential ID at `$MYRLET_HOME/credentials.json` (`0600`). `myrlet logout` clears that file but does not revoke the server-side credential.
- Before sending a stored Admin credential, the CLI checks that the configured Hub origin matches the stored origin; a mismatch fails locally without sending the token. `MYRLET_ADMIN_TOKEN`, when set, is an ordinary revocable Admin credential and is sent only to the configured Hub.
- A valid credential with an insufficient tier receives `403 Forbidden` with `requiredTier` and `currentTier`; an owner-tier Worker without authority on the Task receives `403 NotTaskOwner` with no tier fields. An invalid or missing credential receives `401`. A Task outside a Worker's visibility boundary reads as `404`.

The tier model is owned by [Authorization — Principals and permission tiers](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#principals-and-permission-tiers); read visibility by [Authorization — Task read visibility](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#task-read-visibility).

`show <task-id>` returns the full record when the caller may read it: Owner/Admin, the claiming Worker, or a Worker with `read` on the Task's Space. A Task outside that boundary is concealed as `404`; dependency, parent, child, or related-Task edges never grant read access. Related entries attached to a full record are limited summaries filtered to readable Spaces, and a full read has no `summary` key. The full record's run object carries an optional `endOutcome`: `completed`, `failed`, or `interrupted` for the final native Harness turn when the Worker observed a conclusive ending; an absent field means unknown and is never a success verdict. The full record also carries derived `rounds` (`current`, `observed`, `settled`, `completedSteps`, `knownSteps`, `activeMs`, `usage`), the claim `claimReleasedAtMs`, and the freshness flags `workerOnline` and `controlAvailable`. Task-level usage lives under `rounds.usage`; the run object carries no usage. Task writes require coordination authority (Owner/Admin tier, or a Worker with `collaborate` on the Task's Space for live control); Task ownership is coordination metadata and never an authorization boundary. The CLI never decides whether the write is allowed and always lets the Hub answer. A related list reports `relatedTruncated: true` when a Task has more direct relatives than the bounded page shows.

## Task Ownership

Task writes print a receipt (`id`, execution `status` or null, `ownerWorkerId`). Use `show` for the current definition, claim and evidence. Submit `{"kind":"coordination","title":"Review"}` with `submit --file` for grouping. Read its derived `status` together with `kind`. Only executions support `retry` and explicit sibling dependencies. Updates send a single PATCH. Omitted routing and execution fields stay unchanged.

Ownership semantics are owned by [Authorization — Task ownership](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#task-ownership): Task owner assignment is coordination metadata, not an authorization boundary, and creator provenance is immutable. A Task submitted with a Worker credential records that Worker as both owner and creator; an Admin-submitted Task has no owner. Any owner-tier Worker may take ownership with `myrlet take <task-id>` (`POST /v1/tasks/{id}/owner`), which emits `task.owner_changed`. The executing Worker gains no authority from its claim.

## Worker Trust

The Hub enables the `requireWorkerApproval` gate by default. A newly paired Worker is `pending` and claims nothing until an Admin runs `myrlet approve worker:<id>`; the gate is owned by [Authorization — Worker trust and approval](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#worker-trust-and-approval). The Hub schedules against the latest inventory the Worker reports in `worker.hello`, so there is no separate configuration-apply step. The policy is readable and editable through the Hub API (`GET`/`PATCH /v1/settings/security-trust`), the Web Settings **Security & Trust** group, and `myrlet show policy` / `myrlet update policy --auto-approve <bool>`.

Task `requiredCapabilities` and a Worker's `worker.yaml` `capabilities` must name entries in the Hub's Admin-managed list; see [Authorization — Capability list](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#capability-list).

## Environment & Exit Codes

- `MYRLET_HUB_URL`: Hub base URL (default `http://127.0.0.1:4140`).
- `MYRLET_HUB_CA_FILE`: optional additional PEM CA bundle for a private-CA Hub; the CLI still verifies the chain and hostname.
- `MYRLET_ADMIN_TOKEN`: optional CLI-only Admin override for non-interactive use (never printed, never grants Local Root); sent only to the configured Hub.
- `MYRLET_HOME`: data root; supplies the stored Admin credential and the Worker credential, and locates the Worker control socket and the Hub-local `hub/admin.sock`.
- Exit codes: `0` success, `1` Hub/network/decode/IO error, a refused `append`/`pause`/`close`, or a `context` the Worker cannot return, `2` CLI usage or missing env, `8` targeted `watch` timeout.
