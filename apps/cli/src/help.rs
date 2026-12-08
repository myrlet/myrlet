//! Static help text: the grouped summary and one complete usage block per command.
//!
//! The table below is the single source of per-command usage. It lists every flag the
//! parser accepts for that command, exactly as documented in
//! `skills/myrlet/references/cli.md`.

/// The grouped summary printed by `myrlet --help`.
pub const SUMMARY: &str = "\
myrlet - Myrlet Hub CLI

USAGE
  myrlet [--json] <command> [<target>] [<argument>...] [--flag <value>...]

  Every command is one English word. A bare target is a Task ID; other resources
  use worker:<id>, space:<id>, prompt:hub|prompt:space:<id>|prompt:worker:<id>,
  capability:<name>, device:<request-id>, credential:<id>, policy, or web-token.
  `--json` is accepted wherever a flag is accepted. `list` takes a plural kind.
  `--local` selects Hub-local Root and never uses HTTP. Results go to stdout;
  diagnostics go to stderr.

RESOURCE MANAGEMENT
  list        List tasks, workers, spaces, prompts, capabilities, or devices
  show        One Task, worker:<id>, space:<id>, prompt:<scope>, or policy
  download    Download one confirmed Artifact to --output <path>
  create      task --title <t> (draft) | space:<id> --name <n> |
              capability:<name> --description <t> | web-token --local
  update      <task-id> [flags] | worker:<id> [flags] | space:<id> --name <n> |
              prompt:<scope> --file <p> | policy --auto-approve <bool>
  delete      space:<id> | prompt:<scope> | capability:<name>

TASK COORDINATION
  submit      Submit inline (--title/--prompt) or from a full TaskDefinition (--file)
  import      Atomically submit up to 100 Tasks from a --file Bundle
  trigger     Manually release an existing draft Task under the same ID
  cancel      Cancel a non-terminal Task
  retry       Submit a new Task with the same definition and sourceTaskId
  finish      Finish a coordination-only Task that was never claimed
  take        Take ownership of a Task
  tree        Bounded ancestors or descendants of a Task
  activity    The Task's ordered Activity timeline
  eligibility Whether a Task is claimable now and which prerequisites block it
  pause       Interrupt a dispatched Harness Task's active turn; it waits for resume
  resume      Continue a paused Task in the same live Session with a new turn
  append      Hand a follow-up (or --steer) message to the live execution
  control     Live control status: condition, wait remaining, queued/held messages
  watch       Follow the Hub event stream, or wait for named Tasks to finish
  stats       Read-only Hub operations overview

EXECUTION (no Hub credential; Worker control socket)
  context     Print the complete claim-captured Context as Markdown
  progress    Ask the Worker to reconcile progress.json
  result      Reconcile the Result copy; --check for advice, --status to compare
  attach      Stage a local file as an Artifact; a relative path resolves against the cwd
  detach      Remove one pending or confirmed Artifact
  link        Register one external HTTP(S) Link
  unlink      Remove one Link
  done        Harness finished; request Result reconciliation (not Finish)

ADMINISTRATION
  login       Device Authorization; store the Admin credential
  logout      Clear the local Admin credential (no server-side revoke)
  whoami      Show the stored credential's Hub origin and ID without sending it
  enroll      Issue a one-time Worker pairing code
  approve     Admit a pending worker:<id>, or approve a device:<request-id> [--local]
  deny        Deny a pending device:<request-id> [--local]
  rotate      Rotate a worker:<id> credential, or rotate web-token [--local]
  revoke      Revoke worker:<id>, revoke credential:<id> [--local], or revoke --all --local

EXAMPLES
  myrlet list tasks --status dispatched
  myrlet show prompt:hub
  myrlet download <task-id> <artifact-id> --output report.pdf
  myrlet update prompt:space:myrlet --file prompts/spaces/myrlet.md
  myrlet context <task-id>
  myrlet attach <task-id> report.pdf
  myrlet done <task-id>

env: MYRLET_HUB_URL (default http://127.0.0.1:4140),
     MYRLET_ADMIN_TOKEN (optional Admin override; never grants Local Root),
     MYRLET_HUB_CA_FILE (optional additional PEM CA bundle),
     MYRLET_HOME (Admin/Worker credential and local control sockets)

Run 'myrlet <command> --help' for its flags.
";

/// Complete usage for one command.
const COMMANDS: &[(&str, &str)] = &[
    (
        "list",
        "\
myrlet list tasks [--status <s>] [--parent-task-id <id>] [--space <id>] [--claimed-worker-id <wkr_…>] [--owner-worker-id <wkr_…>] [--limit <n>] [--cursor <c>]
myrlet list workers
myrlet list spaces
myrlet list prompts
myrlet list capabilities
myrlet list devices [--local]

List Hub resources. Tasks are newest-first; filters combine with AND and --cursor continues from a prior page's nextCursor.
Credential: Owner or Admin; `list capabilities` accepts any authenticated tier; `list devices` needs Admin, or Local Root with --local.
",
    ),
    (
        "show",
        "\
myrlet show <task-id>
myrlet show worker:<id>
myrlet show space:<id>
myrlet show prompt:<scope>
myrlet show policy

Show one Task, Worker, Space, scoped Prompt, or the Worker approval policy.
Credential: Worker, Owner, or Admin for a Task; Owner or Admin for a Worker, Space, Prompt, or the policy.
",
    ),
    (
        "download",
        "\
myrlet download <task-id> <artifact-id> --output <path>

Download one confirmed Artifact's exact bytes. The metadata comes from Task detail; the bytes
stream to a temporary file beside --output, are verified against the confirmed byte count and
SHA-256, and are published without overwriting an existing destination. --json prints a compact
receipt; Artifact bytes never reach stdout.
Credential: Worker, Owner, or Admin; the Task must be fully readable.
",
    ),
    (
        "create",
        "\
myrlet create space:<id> --name <name>
myrlet create capability:<name> --description <text>
myrlet create task --title <t> [--prompt <p>] [--space <id>] [--repeat] [--idempotency-key <key>]
myrlet create web-token --local

Create a Space, a capability name, a draft Task, or the initial Web Admin Token.
A draft Task is visible and editable but never authorized for execution; release it with `myrlet trigger <task-id>`. --repeat makes the manual trigger create one successor draft in the same transaction.
Credential: Admin for space/capability; Owner or Admin for task; Local Root with --local for web-token. `create prompt:<scope>` is a usage error: a scope's Prompt slot already exists and is written with `update prompt:<scope> --file <path>`.
",
    ),
    (
        "update",
        "\
myrlet update <task-id> [--title <t>] [--prompt <p>] [--space <id>] [--depends-on <id>]... [--capability <name>]... [--clear-capabilities] [--preferred-worker-id <wkr_…>] [--clear-preferred-worker] [--preferred-role <role>] [--clear-preferred-role] [--preferred-executor-kind claude|codex|pi|process] [--clear-preferred-executor-kind] [--file <update.json>] [--idempotency-key <key>]
myrlet update worker:<id> [--permission-tier worker|owner] [--name <t>] [--role <r>]...
myrlet update space:<id> --name <name>
myrlet update prompt:<scope> --file <path>
myrlet update policy --auto-approve <bool>

Edit an unclaimed Task, a Worker's attributes, a Space name, one scope's Prompt, or the Worker approval policy.
Credential: Owner or Admin for a Task; Admin for a Worker, Space, Prompt, or the policy.
",
    ),
    (
        "delete",
        "\
myrlet delete space:<id>
myrlet delete prompt:<scope>
myrlet delete capability:<name>

Delete an unreferenced Space, one scope's Prompt, or a capability name.
Credential: Admin.
",
    ),
    (
        "submit",
        "\
myrlet submit [--idempotency-key <key>] --title <t> --prompt <p> [--parent-task-id <id>] [--source-task-id <id>] [--space <id>] [--depends-on <id>]... [--tag <tag>]... [--capability <name>]... [--input <json>] [--expected-output <json>] [--ref <string>]... [--preferred-worker-id <wkr_…>] [--preferred-role <role>] [--preferred-executor-kind claude|codex|pi|process] [--preferred-model <model>] [--timeout-seconds <n>]
myrlet submit --file <def.json> [--idempotency-key <key>]

Submit a Task inline or from a full TaskDefinition. Every claimed Harness-backed Task starts a fresh native Session in its own per-Task directory.
Credential: Owner or Admin.
",
    ),
    (
        "import",
        "\
myrlet import --file <bundle> [--idempotency-key <key>]

Atomically submit up to 100 Tasks from a Bundle.
Credential: Owner or Admin.
",
    ),
    (
        "retry",
        "\
myrlet retry <task-id> [--idempotency-key <key>]

Submit a new Task with the same definition and sourceTaskId = <task-id>; never cancels or replaces the source.
Credential: Owner or Admin.
",
    ),
    (
        "trigger",
        "\
myrlet trigger <task-id> [--idempotency-key <key>]

Manually release an existing draft Task under the same Task ID. The complete executable definition is validated; when every dependency is finished the Task becomes queued, otherwise held. A repeat draft also creates exactly one editable successor draft, reported as nextDraftId. A non-draft, terminal, or already released Task cannot be triggered.
Credential: Owner or Admin.
",
    ),
    (
        "cancel",
        "\
myrlet cancel <task-id> [--reason <text>] [--idempotency-key <key>]

Cancel a non-terminal Task.
Credential: Owner or Admin.
",
    ),
    (
        "finish",
        "\
myrlet finish <task-id> [--idempotency-key <key>]

Finish a coordination-only Task that was never claimed.
Credential: Owner or Admin.
",
    ),
    (
        "take",
        "\
myrlet take <task-id> [--idempotency-key <key>]

Take ownership of a Task; emits task.owner_changed.
Credential: Owner or Admin.
",
    ),
    (
        "tree",
        "\
myrlet tree <task-id> [--direction ancestors|descendants] [--max-depth <n>] [--limit <n>]

Read bounded ancestors or descendants.
Credential: Worker, Owner, or Admin.
",
    ),
    (
        "activity",
        "\
myrlet activity <task-id> [--after <seq>] [--limit <n>]

Read one Task's ordered Activity timeline.
Credential: Worker, Owner, or Admin.
",
    ),
    (
        "eligibility",
        "\
myrlet eligibility <task-id>

Explain whether a Task is claimable now and which unfinished prerequisites block it.
Credential: Worker, Owner, or Admin.
",
    ),
    (
        "pause",
        "\
myrlet pause <task-id> [--request-id <id>]

Interrupt the dispatched Harness Task's active turn; it waits for resume within the fixed wait limit. Prints the outcome, reason and live state; exits 1 unless accepted. Repeat an uncertain request with the same --request-id so it is never applied twice.
Credential: Owner or Admin.
",
    ),
    (
        "resume",
        "\
myrlet resume <task-id> [--message <text>] [--request-id <id>]

Continue a paused Task in the same live Session with a new turn.
Credential: Owner or Admin.
",
    ),
    (
        "append",
        "\
myrlet append <task-id> --message <text> [--steer] [--request-id <id>]

Hand a follow-up message (default) or native steering (--steer) to the live execution; accepted never means consumed.
Credential: Owner or Admin.
",
    ),
    (
        "control",
        "\
myrlet control <task-id>

Live control status of a dispatched Task: condition, wait remaining, queued and held messages, capabilities.
Credential: Owner or Admin; the claiming Worker for its own Task.
",
    ),
    (
        "watch",
        "\
myrlet watch [--cursor <seq>] [--limit <n>]
myrlet watch <task-id>... [--timeout <seconds>]

Without targets, follow the Hub Snapshot and event stream until --limit is reached or the process is stopped.
With one or more bare Task IDs, wait until ANY named Task is finished or cancelled. A target
already terminal at startup returns immediately. --timeout (1..86400 seconds) bounds the whole
wait, including reads and reconnects; reaching it exits 8. A missing or forbidden target is fatal.
Credential: Owner or Admin.
",
    ),
    (
        "stats",
        "\
myrlet stats

Read the Hub operations overview: online/offline/pending Workers, Task counts per status, and the queued backlog.
Credential: Owner or Admin.
",
    ),
    (
        "context",
        "\
myrlet context <task-id>

Print the complete claim-captured Context as Markdown, or the structured context object with --json.
Credential: none; uses the Worker control socket.
",
    ),
    (
        "progress",
        "\
myrlet progress <task-id>

Ask the Worker to reconcile the Harness-written progress.json.
Credential: none; uses the Worker control socket.
",
    ),
    (
        "result",
        "\
myrlet result <task-id>
myrlet result <task-id> --check
myrlet result <task-id> --status

Reconcile the Hub Result copy now, request advisory feedback, or compare local and Hub copies without writing.
Credential: none; uses the Worker control socket.
",
    ),
    (
        "attach",
        "\
myrlet attach <task-id> <path>

Stage one local file and register it as an Artifact; a relative path resolves against the current directory.
Credential: none; uses the Worker control socket.
",
    ),
    (
        "detach",
        "\
myrlet detach <task-id> <artifact-id>

Remove one pending or confirmed Artifact.
Credential: none; uses the Worker control socket.
",
    ),
    (
        "link",
        "\
myrlet link <task-id> <url> [--title <title>]

Register one external HTTP(S) Link; Myrlet never fetches it.
Credential: none; uses the Worker control socket.
",
    ),
    (
        "unlink",
        "\
myrlet unlink <task-id> <link-id>

Remove one Link.
Credential: none; uses the Worker control socket.
",
    ),
    (
        "done",
        "\
myrlet done <task-id>

Report that the Harness finished and request Result reconciliation. Finish is
reported only when the Worker observes execution end.
Credential: none; uses the Worker control socket.
",
    ),
    (
        "login",
        "\
myrlet login

Start Device Authorization, show the request ID/user code/verification URL, poll, and store the one-time credential at $MYRLET_HOME/credentials.json (0600).
Credential: none.
",
    ),
    (
        "logout",
        "\
myrlet logout

Clear the local Admin credential file; does not revoke the server-side credential.
Credential: none.
",
    ),
    (
        "whoami",
        "\
myrlet whoami

Show the stored Admin credential's Hub origin and credential ID without sending it.
Credential: none.
",
    ),
    (
        "enroll",
        "\
myrlet enroll [--ttl-seconds <n>] [--suggested-worker-id <wkr_…>]

Issue a one-time Worker pairing code; --suggested-worker-id supplies a default Worker ID when pairing omits one.
Credential: Admin.
",
    ),
    (
        "approve",
        "\
myrlet approve worker:<id>
myrlet approve device:<request-id> [--local]

Admit a pending Worker to scheduling, or approve one pending Device Authorization request.
Credential: Admin; Local Root with --local for a device request.
",
    ),
    (
        "deny",
        "\
myrlet deny device:<request-id> [--local]

Deny one pending Device Authorization request.
Credential: Admin; Local Root with --local.
",
    ),
    (
        "rotate",
        "\
myrlet rotate worker:<id>
myrlet rotate web-token [--local]

Rotate a Worker credential, or replace the shared Web Admin Token and print it once.
Credential: Admin; Local Root with --local for web-token.
",
    ),
    (
        "revoke",
        "\
myrlet revoke worker:<id>
myrlet revoke credential:<credential-id> [--local]
myrlet revoke --all --local

Revoke a Worker credential, one Admin CLI credential, or every remote Admin credential (and clear the Web token).
Credential: Admin; Local Root with --local for credential or --all.
",
    ),
];

/// Per-command usage text, if the command is known.
pub fn for_command(name: &str) -> Option<&'static str> {
    COMMANDS
        .iter()
        .find(|(command, _)| *command == name)
        .map(|(_, text)| *text)
}
