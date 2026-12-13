# Myrlet CLI Reference

Executable: `myrlet`.

This is the authoritative reference for exact CLI syntax and behavior. The [Myrlet agent skill](../SKILL.md) and the public [Guides](https://github.com/myrlet/myrlet/blob/main/docs/guides/getting-started.md) show task-oriented examples and link here instead of restating the full surface. Authorization semantics remain owned by [Authorization](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#principals-and-permission-tiers); this file records which credential each command needs.

## Grammar

```text
myrlet [--json] <command> [<target>] [<argument>...] [--flag <value>...]
```

- Every command is **one English word**. There are no subcommands or hyphenated command names.
- A **target** names what the command acts on. A bare target is a Task ID. Other resources use a typed locator:

| Locator | Resource |
| --- | --- |
| `<task-id>` | A Task (`16-character ID`). |
| `worker:<worker-id>` | A Worker (`16-character ID`). |
| `space:<space-id>` | A [Space](https://github.com/myrlet/myrlet/blob/main/docs/architecture/spaces.md). |
| `prompt:hub`, `prompt:space:<space-id>`, `prompt:worker:<worker-id>` | The one optional [scoped Prompt](https://github.com/myrlet/myrlet/blob/main/docs/architecture/context.md#scoped-prompts) of a scope; the part after `prompt:` is the Prompt ID. |
| `capability:<name>` | One entry of the Hub capability list. |
| `device:<request-id>` | One pending Admin CLI Device Authorization request (`req_…`). |
| `credential:<credential-id>` | One issued Admin CLI credential (`adm_…`). |
| `policy` | The Hub Worker approval policy. |
| `webtoken` | The shared randomly generated Web Admin Token. |
| `password` | The shared operator-chosen Web login passphrase. |

- `list` takes a plural kind: `tasks`, `workers`, `spaces`, `prompts`, `capabilities`, or `devices`.
- `check` takes the literal target `config`. `import` takes the optional literal target `worker`; without it, `import --file <bundle>` imports a Task Bundle.
- `--json` may appear anywhere a flag is accepted. Results write to `stdout`; diagnostics write to `stderr`. Under `--json`, most commands write a single result object to `stdout` and, on failure, a structured error object as the final `stderr` line. Two command-specific shapes are intentional: `login` writes its device-authorization progress to `stderr` before that final error object, and `watch` streams one JSON object per line on `stdout`. `--help` (or `-h`) prints the grouped command summary.
- `--local` selects Hub Local Root for the commands marked **Local Root**. It connects only to `$MYRLET_HOME/hub/admin.sock`, ignores `MYRLET_HUB_URL` and `MYRLET_ADMIN_TOKEN`, and never falls back to HTTP; the Hub accepts it only from the OS administrator. `--local` on any other command is a usage error.
- Routine commands are non-interactive. `create password` and `rotate password` are the exception: they read the passphrase twice from a controlling terminal with echo disabled, never accept it as a command argument, and change nothing on a mismatch, interrupted read, or absent terminal. `--idempotency-key` is optional on Task mutations; when omitted the CLI generates a fresh key. Supply an explicit key when you may retry the same request after a lost response.

## Resource management

| Command | Credential | Purpose |
| --- | --- | --- |
| `myrlet list tasks [--status <s>] [--parent-task-id <id>] [--space <id>] [--claimed-worker-id <worker-id>] [--owner-worker-id <worker-id>] [--limit <n>] [--cursor <c>]` | Owner or Admin | Global Task summaries, newest-first; filters combine with `AND`, `--cursor` continues from a prior page's `nextCursor` |
| `myrlet list workers` | Owner or Admin | Enrolled Workers, tier, approval, and scheduling inventory |
| `myrlet list spaces` | Owner or Admin | The Space catalog, id-ordered |
| `myrlet list prompts` | Owner or Admin | Configured scoped Prompts: `id`, `name`, byte length, `isDefault`, timestamps. A fresh Hub starts with an editable default Hub Prompt; new Spaces and Workers are empty |
| `myrlet list capabilities` | Any authenticated tier | The Hub's Admin-managed capability list |
| `myrlet list devices [--local]` | Admin, or Local Root with `--local` | Pending Device Authorization requests and issued Admin CLI credentials; device codes are never shown |
| `myrlet show <task-id>` | Worker, Owner, or Admin | One Task: full for the Worker's claimed Task, Owner/Admin, or a one-hop summary for a directly related Task |
| `myrlet download <task-id> <artifact-id> --output <path>` | Worker, Owner, or Admin | Download one confirmed Artifact. Reads the confirmed metadata from Task detail, streams the bytes to a temporary file beside `<path>`, verifies the confirmed byte count and SHA-256, then publishes atomically without overwriting an existing destination. `--json` prints a compact `taskId`, `artifactId`, `output`, `sizeBytes`, and `sha256` receipt; Artifact bytes never go to stdout. A one-hop related summary is not enough for a full download |
| `myrlet show worker:<id>` | Owner or Admin | One Worker, tier, approval, scheduling inventory (with derived `unknownCapabilities`), and claimable Task IDs |
| `myrlet show space:<id>` | Owner or Admin | One Space |
| `myrlet show prompt:<scope>` | Owner or Admin | One Prompt; prints its Markdown text, or the full record including `isDefault` with `--json` |
| `myrlet show policy` | Owner or Admin | The Worker approval policy |
| `myrlet create space:<id> --name <name>` | Admin | Create a Space; a duplicate id is a conflict |
| `myrlet create capability:<name> --description <text>` | Admin | Add a capability name to the list |
| `myrlet create task --title <t> [--prompt <p>] [--space <id>] [--repeat] [--idempotency-key <key>]` | Owner or Admin | Save a `draft` Task without authorizing execution. A title suffices and `prompt` may be omitted; `--space` defaults to `general`; `--repeat` opts into one successor draft on manual trigger. Prints the created `TaskRecord` |
| `myrlet create webtoken --local` | Local Root | Create the initial Web Admin Token; prints it once |
| `myrlet create password --local` | Local Root | Create the initial Web login passphrase; prompts twice with echo disabled and prints no secret |
| `myrlet update <task-id> [--title <t>] [--prompt <p>] [--space <id>] [--depends-on <id>…] [--capability <name>…] [--clear-capabilities] [--preferred-worker-id <worker-id>] [--clear-preferred-worker] [--preferred-role <r>] [--clear-preferred-role] [--preferred-executor-kind claude\|codex\|pi\|process] [--clear-preferred-executor-kind] [--completion-policy auto\|manual] [--file <update.json>] [--idempotency-key <key>]` | Owner or Admin | Edit an unclaimed Task. Every omitted field stays unchanged; `--space` must reference an existing Space; `--capability` replaces `requiredCapabilities` and `--clear-capabilities` empties it; the `--preferred-*` flags set a soft preference and their `--clear-preferred-*` counterparts clear it (`null`). A value flag and its `--clear-…` flag conflict, and at least one option is required. `--file` takes a JSON object of fields to change and may supply the base routing. Never editable: `parentTaskId`, `sourceTaskId`, `clientRef` |
| `myrlet update worker:<id> [--permission-tier worker\|owner] [--name <t>] [--role <r>]...` | Admin | Set any present Worker attribute; never creates a credential or Agent identity |
| `myrlet update space:<id> --name <name>` | Admin | Rename a Space |
| `myrlet update prompt:<scope> --file <path>` | Admin | Create or replace the scope's one Prompt from a UTF-8 Markdown file; the Space or Worker must exist |
| `myrlet update policy --auto-approve <bool>` | Admin | Enable or disable automatic Worker approval |
| `myrlet delete space:<id>` | Admin | Delete an unreferenced Space and its Prompt; `general` and referenced Spaces are protected |
| `myrlet delete prompt:<scope>` | Admin | Delete the scope's Prompt; an unconfigured Prompt is `404` |
| `myrlet delete capability:<name>` | Admin | Remove a capability name; fails while a non-terminal Task still requires it |

`create` applies only to resources that are created with their own identity. A scope's Prompt slot already exists with the scope, so `update prompt:…` both creates and replaces it, and `create prompt:…` is a usage error.

## Task coordination

| Command | Credential | Purpose |
| --- | --- | --- |
| `myrlet submit [--idempotency-key <key>] --title <t> --prompt <p> [--parent-task-id <id>] [--source-task-id <id>] [--space <id>] [--depends-on <id>]... [--tag <tag>]... [--capability <name>]... [--input <json>] [--expected-output <json>] [--ref <string>]... [--preferred-worker-id <worker-id>] [--preferred-role <role>] [--preferred-executor-kind claude\|codex\|pi\|process] [--preferred-model <model>] [--timeout-seconds <n>] [--completion-policy auto\|manual]` | Owner or Admin | Submit inline; `--space` defaults to `general`, `--capability` names come from the Hub capability list, `--input`/`--expected-output` take JSON values, and the `--preferred-*` flags set soft routing preferences. Omit `--preferred-model` for the Harness default; an explicit value passes through verbatim |
| `myrlet submit --file <def.json> [--idempotency-key <key>]` | Owner or Admin | Submit from a full `TaskDefinition` |
| `myrlet import --file <bundle> [--idempotency-key <key>]` | Owner or Admin | Atomically submit up to 100 Tasks from a Bundle |
| `myrlet trigger <task-id> [--idempotency-key <key>]` | Owner or Admin | Manually release an existing `draft` Task under the same Task ID. Validates the complete definition and applies the ordinary readiness rule (`queued` when all dependencies are `finished`, otherwise `held`). Prints `taskId`, `status`, and `nextDraftId` (`null` for an ordinary draft; the one successor draft for a repeat draft). A non-draft, terminal, or already released Task is a conflict; an incomplete definition is invalid input and leaves the draft unchanged |
| `myrlet retry <task-id> [--idempotency-key <key>]` | Owner or Admin | Business retry: submit a **new** Task with the same definition and `sourceTaskId` = `<task-id>`; never cancels or replaces the source |
| `myrlet cancel <task-id> [--reason <t>] [--idempotency-key <key>]` | Owner or Admin | Cancel a non-terminal Task |

| `myrlet take <task-id> [--idempotency-key <key>]` | Owner or Admin | Take ownership of a Task; emits `task.owner_changed` |
| `myrlet tree <task-id> [--direction ancestors\|descendants] [--max-depth <n>] [--limit <n>]` | Worker, Owner, or Admin | Bounded ancestors/descendants for Owner/Admin; Worker access anchors to its claimed Task and returns one-hop related summaries |
| `myrlet activity <task-id> [--after <seq>] [--limit <n>]` | Worker, Owner, or Admin | The Task's ordered Activity timeline; the claiming Worker for its own Task, Owner/Admin for any Task |
| `myrlet eligibility <task-id>` | Worker, Owner, or Admin | Whether a Task is claimable right now and which unfinished prerequisites block it |
| `myrlet append <task-id> --message <text> [--steer] [--request-id <id>]` | Owner or Admin | Hand a follow-up message (default) or native active-turn steering (`--steer`) to a live `dispatched` Harness execution; a settled `manual` execution accepts it as the next turn in the same native Session. Prints `outcome`, optional `delivery` and `reason`, and exits 1 unless `accepted`. `accepted` never means consumed; `heldByWorker` means the Worker holds the follow-up until the active turn ends and loses it on restart. Repeat an `uncertain` request with the same `--request-id` (default: a fresh ID) so it is never applied twice |
| `myrlet close <task-id> [--request-id <id>]` | Owner or Admin | Gracefully close a live `dispatched` interactive execution under either completion policy, using existing Task write authority and the same request correlation as Append. The Worker finishes the current turn and any accepted follow-ups, then closes; new Appends are rejected once accepted. Prints `outcome` and optional `reason` (no `delivery`); exits 1 unless `accepted`. Accepted means the drain request is latched, not Finish. Retry `uncertain` with the same `--request-id`; never automatically retry. No execution-local self-close command |
| `myrlet watch [<task-id>...] [--timeout <seconds>] [--cursor <seq>] [--limit <n>]` | Owner or Admin | Follow the global Snapshot and event stream, or wait until any named Task reaches a terminal state (see [Watch](#watch)) |
| `myrlet stats` | Owner or Admin | Read-only Hub operations overview: online/offline/pending Workers, Task counts per status, and the queued backlog |

## Worker setup

Worker-local setup commands run before the daemon starts. They use `MYRLET_HOME` but never the Worker control socket.

| Command | Credential | Purpose |
| --- | --- | --- |
| `myrlet check config` | None | Validate `$MYRLET_HOME/worker/worker.yaml` with the Worker startup schema and rules. Read-only and offline: no credential read, Instance Lock, binary/Session resolution, or Hub call |
| `myrlet pair [--hub-url <url>] [--worker-id <worker-id>]` | None; enrollment code on stdin | Redeem a one-time code and write `$MYRLET_HOME/worker/credentials.json` (`0600`) atomically. An existing `worker.yaml` supplies the default Hub URL and private CA; `--hub-url` is required when it is absent. The Worker Instance Lock refuses the write while the daemon runs |
| `myrlet import worker --file <path>` | None | Bind the issued Worker credential to the Hub in `worker.yaml` (or the CLI Hub URL if unconfigured) and store it atomically at `$MYRLET_HOME/worker/credentials.json` (`0600`). The Worker Instance Lock refuses the write while the daemon runs |
| `myrlet import worker --stdin` | None | Read the credential document from standard input with the same validation, locking, permissions, and output as `--file` |

## Execution

These commands run inside a Harness started by a Worker. They take **no Hub credential**: each writes one JSON request to `$MYRLET_HOME/worker/control.sock` and reads one `LocalReply` that separates `localReceipt` from `hubConfirmed`. A Task ID this Worker never registered is rejected locally. The control-socket rule is owned by [Worker protocol — Worker local state, control socket, and shutdown](https://github.com/myrlet/myrlet/blob/main/docs/architecture/worker-protocol.md#worker-local-state-control-socket-and-shutdown).

| Command | Purpose |
| --- | --- |
| `myrlet context <task-id>` | The complete claim-captured Context: `# Hub`, `# Space`, `# Worker`, and `# Task` sections as Markdown, or the structured `context` object with `--json`. Works while the Hub is unreachable and after a Worker restart |
| `myrlet progress <task-id>` | Ask the Worker to reconcile the Harness-written `progress.json`; the CLI supplies no path or body |
| `myrlet result <task-id>` | Reconcile the Hub Result copy now |
| `myrlet result <task-id> --check` | Advisory Markdown feedback on `result.md`; never blocks |
| `myrlet result <task-id> --status` | Compare local and Hub copies without writing |
| `myrlet attach <task-id> <path>` | Stage one local file and register it as an Artifact; a relative path is resolved against the Harness working directory |
| `myrlet detach <task-id> <artifact-id>` | Remove one pending or confirmed Artifact; affects only that Artifact |
| `myrlet link <task-id> <url> [--title <title>]` | Register one external HTTP(S) Link |
| `myrlet unlink <task-id> <link-id>` | Remove one Link |
| `myrlet done <task-id>` | Reports that the Harness finished its current work and requests Result reconciliation; it is not a Close command. Finish is reported only when the Worker observes execution end |

`context` prints Prompt texts verbatim and never paginates or truncates. When the Worker cannot return the complete Context (unknown Task, missing snapshot, or a reply over the bound), it prints nothing on `stdout`, reports the reason as an ordinary error on `stderr` (a JSON error object with `--json`), and exits `1`. The other execution commands keep printing their `LocalReply`, including `localReceipt: false`, and exit `0`. Its format and budget are owned by [Scoped Prompts and Context](https://github.com/myrlet/myrlet/blob/main/docs/architecture/context.md#context).

`attach` copies the file into the Worker's private Task staging directory, persists the pending intent, and returns `artifactId`. It rejects a missing path, a symlink, a non-regular file, an invalid display filename, or a file over the fixed Artifact bound. `deliverableOutcome` states the Hub result: `confirmed` (the Hub acknowledged the operation), `pending` (not yet acknowledged but still retryable, including while disconnected), or `rejected` (the Hub permanently refused it and the Worker discarded the local intent). `hubConfirmed` is true only for `confirmed`. `link` stores only the URL and optional title; Myrlet never fetches the resource. `detach` and `unlink` remove exactly one entry and leave the other Deliverable parts untouched. The complete operation, retention, and authorization rules are owned by [Deliverables](https://github.com/myrlet/myrlet/blob/main/docs/architecture/deliverables.md).

`progress <task-id>` asks the Worker to reread its recorded `progress.json`, validate and normalize the whole report, and send it only if it changed. It never requests Finish. Keep one Task-level snapshot across follow-ups; append steps for additional work and retain completed steps and actual timestamps. No per-message segmentation or Progress-driven lifecycle. A local receipt alone does not confirm Hub storage: `hubConfirmed` is true only for the current normalized value with a known Hub acknowledgement, and a valid report awaiting delivery is pending and unconfirmed. On invalid input the `outcome` names the validation failure and the Worker makes no Hub write; if the socket is unavailable there is no local receipt at all. See [Worker protocol — Progress sync](https://github.com/myrlet/myrlet/blob/main/docs/architecture/worker-protocol.md#progress-sync).

## Administration

| Command | Credential | Purpose |
| --- | --- | --- |
| `myrlet login` | None; Device Authorization | Start Device Authorization, show the request ID/user code/verification URL, poll, and store the one-time credential at `$MYRLET_HOME/credentials.json` (`0600`). With `--json`, the approval instructions are progress on `stderr` and `stdout` carries exactly one object (`hubOrigin`, `credentialId`) on success, or nothing on failure |
| `myrlet logout` | None | Clear the local Admin credential file; does not revoke the server-side credential |
| `myrlet whoami` | None | Show the stored Admin credential's Hub origin and credential ID without sending it |
| `myrlet enroll [--ttl-seconds <n>] [--suggested-worker-id <worker-id>]` | Admin | Operator bootstrap: issue a one-time pairing code; `--suggested-worker-id` supplies a default Worker ID when pairing omits one |
| `myrlet approve worker:<id>` | Admin | Admit a pending Worker to scheduling; repeating it succeeds |
| `myrlet approve device:<request-id> [--local]` | Admin, or Local Root with `--local` | Approve one pending Device Authorization request |
| `myrlet deny device:<request-id> [--local]` | Admin, or Local Root with `--local` | Deny one pending Device Authorization request |
| `myrlet rotate worker:<id>` | Admin | Rotate a Worker credential |
| `myrlet rotate webtoken [--local]` | Admin CLI credential, or Local Root with `--local` | Replace the shared Web login credential with a fresh random Web Admin Token; prints the new token once and signs out every browser session |
| `myrlet rotate password --local` | Local Root | Replace the shared Web login credential with a passphrase; prompts twice with echo disabled and signs out every browser session |
| `myrlet revoke worker:<id>` | Admin | Revoke a Worker credential |
| `myrlet revoke credential:<credential-id> [--local]` | Admin, or Local Root with `--local` | Revoke one Admin CLI credential; remote self-revocation is refused |
| `myrlet revoke --all --local` | Local Root | Revoke every remote Admin credential, clear the shared Web login credential and all browser sessions, and invalidate pending requests |

## Watch

`myrlet watch` has two modes. With no positional target it follows the Hub event log. With one or more bare Task IDs it waits for a named Task instead of streaming global traffic.

### Global event stream (no targets)

`myrlet watch` without a target is a long-running Owner or Admin command that follows the Hub event log. It prints one Snapshot line, then one line per event, and keeps streaming until `--limit` is reached or the process is stopped. The current end of the log is not an exit condition. `--cursor` and `--limit` apply only to this mode; combining either with a target is a usage error.

- **Output.** `--json` prints one JSON object per line: `{"type":"snapshot","snapshot":…}` first, then `{"type":"event","event":…}`. Without `--json` the lines are `snapshot: <n> task(s), <n> worker(s), eventCursor <seq>` and `event <seq> <kind> at <createdAtMs>`. Snapshot lines are never events and never count toward `--limit`.
- **Start and cursor.** The command always reads `GET /v1/snapshot` first and prints that Snapshot line. `--cursor <seq>` resumes after that sequence (sent as `Last-Event-ID`); without it, the initial Snapshot's `eventCursor` is the starting point. A failure to read a Snapshot is fatal (`exit 1`), even when the underlying error would be retryable on the event stream.
- **Clean EOF.** A closed event stream is a normal reconnect, not an exit: the command reopens `GET /v1/events` with the last sequence it printed and continues, without printing another Snapshot line. The stream resumes after the last printed event, and the reopen waits for the current reconnect delay (below).
- **Transient errors and backoff.** Transport failures (connect, DNS, TLS, or response-read failures) and HTTP `408`, `429`, `502`, `503`, and `504` are retried indefinitely from the last printed sequence. These retries print no diagnostic line. The delay starts at 500 ms and doubles — 500 ms, 1 s, 2 s, 4 s, 8 s, then 10 s — with a **10 s cap on the delay**, not on the number of attempts. A stream that delivered at least one event restarts the delay at 500 ms; a stream that closed without delivering keeps the current delay growing. There is no finite retry limit or give-up timer.
- **Expired cursor.** HTTP `410 CursorExpired` is the only reconnect that re-anchors: the command re-reads the Snapshot, prints a new Snapshot line, resets the delay, and resumes after the new Snapshot's `eventCursor`. Events between the expired cursor and the new cursor are not emitted as event lines; the new Snapshot carries their resulting state. This is the only case that prints a second or later Snapshot line.
- **Fatal errors.** Any other error exits immediately with code `1` and an `error: …` line on `stderr`: for example `401 Unauthorized`, `403` for an insufficient tier, other non-retryable HTTP statuses such as `500`, an undecodable Snapshot or SSE frame, an SSE frame over the buffer limit, an invalid Hub URL, or a write failure. These are never retried.
- **Stopping.** There is no shutdown command and the CLI installs no signal handler. `Ctrl-C` (`SIGINT`) or `SIGTERM` terminates the process; a shell reports status `130` or `143`. The command writes each line to `stdout` and never calls `flush()` itself, so termination by signal is not a synchronized stop: no guarantee is made that a line written immediately before it has already reached the reader. `--limit <n>` is the clean stop: it exits `0` immediately after the n-th event of this invocation, counting replayed events and never Snapshot lines. `--limit 0` prints the initial Snapshot and exits `0` without opening the event stream. `--limit` is not a Hub query parameter, and reconnects neither reset the count nor cause an early exit.
- **Exit codes.** `0` after `--limit` is satisfied; `1` for a fatal Hub, network, decode, or I/O error; `2` for CLI usage. Reaching the end of the log alone is not an exit.

### Targeted wait (one or more Task IDs)

```sh
myrlet --json watch ABCDEFGHJKMNPQRS ABCDEFGHJKMNPQRT --timeout 600
```

One background call waits until **any** named Task is `finished` or `cancelled`, then prints exactly one decision object and exits. A target already terminal on entry returns immediately, without opening the event stream. The Owner reviews the returned Tasks with `show` and re-arms with only `remaining`.

- **Output.** Targeted JSON mode is silent while waiting: no Snapshot line and no event line is ever printed. On a normal wake it prints one compact object:
  `{"outcome":"terminal","terminal":[{"id":"ABCDEFGHJKMNPQRS","status":"finished"}],"remaining":["ABCDEFGHJKMNPQRT"]}`.
  On timeout it prints `{"outcome":"timeout","terminal":[],"remaining":["ABCDEFGHJKMNPQRS","ABCDEFGHJKMNPQRT"]}`. `terminal` and `remaining` both keep the argument order; `remaining` holds every requested ID not observed terminal. Results, Activity, Deliverables, and archives are fetched separately. Without `--json` the same decision prints as `outcome:`, `terminal:`, and `remaining:` lines.
- **Verification.** The command anchors the event cursor (`GET /v1/tasks?limit=1` → `eventCursor`) **before** reading any target, then reads each target authoritatively with `GET /v1/tasks/{id}`. A SSE event is only an invalidation hint: the status in `terminal` always comes from a fresh authoritative read, never from an event payload or a cached value. A target whose state cannot be verified stays in `remaining`; it is never reported terminal. `finished` is an observation, not a success or failure verdict, and `cancelled` is terminal but not proof that a remote process stopped.
- **Events, replay, and reconnects.** The first stream subscribes from the anchor, so a Task finishing between the initial read and the subscription is replayed rather than missed. Unrelated cluster events do not wake the wait; a lifecycle event naming another Task is ignored. Reconnects follow the same 500 ms → 10 s backoff as the global stream and re-read authoritative state. `410 CursorExpired` re-anchors and re-reads every target; it prints no Snapshot line.
- **Timeout.** `--timeout <seconds>` (`1..=86400`) bounds the whole command: the initial anchor, every target read, streaming, and backoff all share one deadline. Without `--timeout` a targeted wait has no deadline. A missing target (`404`), a forbidden one (`403`), or an authentication failure (`401`) is fatal instead of silently ignored.
- **Exit codes.** `0` when at least one target is observed terminal (including `cancelled`); `8` when an explicit `--timeout` is reached, with the timeout decision on `stdout`; `1` for a fatal Hub, network, decode, or I/O error; `2` for CLI usage. A timeout is not an error line on `stderr`.
- **Usage.** At least one bare `<task-id>` selects targeted mode; `--timeout` without a target, `--cursor`/`--limit` with one, a repeated target, or a non-Task locator is a usage error. One targeted wait uses a single event subscription rather than repeated `show` polling. Stopping by signal behaves as in the global stream.

## Credentials and Tiers

The CLI presents the credential the command needs and never selects or infers a tier; the Hub decides.

- Credential lookup order is: explicit `MYRLET_ADMIN_TOKEN`, a readable root-level `$MYRLET_HOME/credentials.json`, then `$MYRLET_HOME/worker/credentials.json` only when the root-level file is absent or unreadable. A readable but Hub-rejected or Hub-mismatched Admin credential fails closed; it never silently downgrades to Worker authority.
- Admin commands (`enroll`, `approve`, `deny`, `rotate`, `revoke`, every `create`, `delete`, and `update` of a non-Task target, and `list devices`) require an Admin credential. They never fall back to a Worker credential.
- A Worker or Owner Agent uses the Hub-issued Worker credential at `$MYRLET_HOME/worker/credentials.json`. A `worker`-tier credential is limited to its claimed Task and one-hop related summaries; an `owner`-tier credential adds global reads and Task coordination under the Task ownership rules.
- `myrlet login` obtains a per-device Admin CLI credential through Device Authorization; it stores the canonical Hub origin, a credential ID, and the token at `$MYRLET_HOME/credentials.json` (`0600`). `myrlet logout` clears that file but does not revoke the server-side credential.
- Before sending a stored Admin credential, the CLI checks that the configured Hub origin matches the stored origin; a mismatch fails locally without sending the token. `MYRLET_ADMIN_TOKEN`, when set, is an ordinary revocable Admin credential and is sent only to the configured Hub.
- A valid credential with an insufficient tier receives `403 Forbidden` with `requiredTier` and `currentTier`; an owner-tier Worker without authority on the Task receives `403 NotTaskOwner` with no tier fields. An invalid or missing credential receives `401`. A Task outside a Worker's visibility boundary reads as `404`.

The tier model is owned by [Authorization — Principals and permission tiers](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#principals-and-permission-tiers); read visibility by [Authorization — Task read visibility](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#task-read-visibility).

`show <task-id>` returns the full record when the caller may read it in full; a Worker reading a directly related Task receives only a limited `{ "summary": … }` object (no `task`, `related`, or `relatedTruncated`), and a full read has no `summary` key. The full record's run object carries an optional `endOutcome`: `completed`, `failed`, or `interrupted` for the final native Harness turn when the Worker observed a conclusive ending; an absent field means unknown and is never a success verdict. Task writes require authority on the Task (effective ownership of the Task or an ancestor); the CLI never decides whether the write is allowed and always lets the Hub answer. A related list reports `relatedTruncated: true` when a Task has more direct relatives than the bounded page shows.

## Task Ownership

Task writes print a receipt (`id`, execution `status` or null, `ownerWorkerId`). Use `show` for the current definition, claim and evidence. Submit `{"kind":"coordination","title":"Review"}` with `submit --file` for grouping. Read its derived `status` together with `kind`. Only executions support `retry` and explicit sibling dependencies. Updates send a single PATCH. Omitted routing and execution fields stay unchanged.

Ownership authority is owned by [Authorization — Task ownership](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#task-ownership): a Worker may manage a Task only if it is the effective owner of that Task or of an ancestor. A Task submitted with a Worker credential is owned by that Worker; an Admin-submitted Task has no owner. Any owner-tier Worker may take ownership with `myrlet take <task-id>` (`POST /v1/tasks/{id}/owner`), which emits `task.owner_changed`. The executing Worker gains no authority from its claim.

## Worker Trust

The Hub enables the `requireWorkerApproval` gate by default. A newly paired Worker is `pending` and claims nothing until an Admin runs `myrlet approve worker:<id>`; the gate is owned by [Authorization — Worker trust and approval](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#worker-trust-and-approval). The Hub schedules against the latest inventory the Worker reports in `worker.hello`, so there is no separate configuration-apply step. The policy is readable and editable through the Hub API (`GET`/`PATCH /v1/settings/security-trust`), the Web Settings **Security & Trust** group, and `myrlet show policy` / `myrlet update policy --auto-approve <bool>`.

Task `requiredCapabilities` and a Worker's `worker.yaml` `capabilities` must name entries in the Hub's Admin-managed list; see [Authorization — Capability list](https://github.com/myrlet/myrlet/blob/main/docs/architecture/authorization.md#capability-list).

## Environment & Exit Codes

- `MYRLET_HUB_URL`: Hub base URL (default `http://127.0.0.1:4140`).
- `MYRLET_HUB_CA_FILE`: optional additional PEM CA bundle for a private-CA Hub; the CLI still verifies the chain and hostname.
- `MYRLET_ADMIN_TOKEN`: optional CLI-only Admin override for non-interactive use (never printed, never grants Local Root); sent only to the configured Hub.
- `MYRLET_HOME`: data root; supplies the stored Admin credential and the Worker credential, and locates the Worker control socket and the Hub-local `hub/admin.sock`.
- Exit codes: `0` success, `1` Hub/network/decode/IO error or a `context` the Worker cannot return, `2` CLI usage or missing env.
