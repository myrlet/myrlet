//! Static help text: the grouped summary and one complete usage block per command.
//!
//! Each command's usage is one constant, selected by the command registry in [`crate::args`].
//! Every constant lists exactly the flags the parser accepts, as documented in
//! `skills/myrlet/references/cli.md`.

/// The grouped summary printed by `myrlet --help`.
pub const SUMMARY: &str = "\
myrlet - Myrlet Hub CLI

USAGE
  myrlet [--json] <command> [<target>] [<argument>...] [--flag <value>...]

  Every command is one English word. A bare target is a Task ID; other resources
  use worker:<id>, space:<id>, prompt:hub|prompt:space:<id>|prompt:worker:<id>,
  capability:<name>, device:<request-id>, credential:<id>, policy, webtoken, or
  password.
  `--json` is accepted wherever a flag is accepted. `list` takes a plural kind.
  `--local` selects Hub-local Root and never uses HTTP. Results go to stdout;
  diagnostics go to stderr.

RESOURCE MANAGEMENT
  list        List tasks, workers, spaces, prompts, capabilities, or devices
  show        One Task, worker:<id>, space:<id>, prompt:<scope>, or policy
  download    Download one confirmed Artifact to --output <path>
  create      task --title <t> (draft) | space:<id> --name <n> |
              capability:<name> --description <t> | webtoken --local |
              password --local
  update      <task-id> [flags] | worker:<id> [flags] | space:<id> --name <n> |
              prompt:<scope> --file <p> | policy --auto-approve <bool>
  delete      space:<id> | prompt:<scope> | capability:<name>

TASK COORDINATION
  submit      Submit inline (--title/--prompt) or from a full TaskDefinition (--file)
  import      Atomically submit up to 100 Tasks from a --file Bundle, or
              import worker --file <path> / --stdin to store a Worker credential
  trigger     Manually release an existing draft Task under the same ID
  cancel      Cancel a non-terminal Task
  retry       Submit a new Task with the same definition and sourceTaskId
  finish      Finish a coordination-only Task that was never claimed
  take        Take ownership of a Task
  tree        Bounded ancestors or descendants of a Task
  activity    The Task's ordered Activity timeline
  eligibility Whether a Task is claimable now and which prerequisites block it
  append      Hand a follow-up (or --steer) message to the live execution
  close       Gracefully close a live execution, draining accepted work first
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

WORKER SETUP (before the daemon runs)
  check       Validate worker.yaml offline: check config
  pair        Redeem an enrollment code from stdin and store the Worker credential

ADMINISTRATION
  login       Device Authorization; store the Admin credential
  logout      Clear the local Admin credential (no server-side revoke)
  whoami      Show the stored credential's Hub origin and ID without sending it
  enroll      Issue a one-time Worker pairing code
  approve     Admit a pending worker:<id>, or approve a device:<request-id> [--local]
  deny        Deny a pending device:<request-id> [--local]
  rotate      Rotate a worker:<id> credential, rotate webtoken [--local], or rotate
              password --local
  revoke      Revoke worker:<id>, revoke credential:<id> [--local], or revoke --all --local

EXAMPLES
  myrlet list tasks --status dispatched
  myrlet show prompt:hub
  myrlet download <task-id> <artifact-id> --output report.pdf
  myrlet create password --local
  myrlet update prompt:space:myrlet --file prompts/spaces/myrlet.md
  myrlet context <task-id>
  myrlet attach <task-id> report.pdf
  myrlet check config
  printf '%s\\n' \"$code\" | myrlet pair --hub-url https://myrlet.example.com
  myrlet done <task-id>

env: MYRLET_HUB_URL (default http://127.0.0.1:4140),
     MYRLET_ADMIN_TOKEN (optional Admin override; never grants Local Root),
     MYRLET_HUB_CA_FILE (optional additional PEM CA bundle),
     MYRLET_HOME (Admin/Worker credential and local control sockets)

Run 'myrlet <command> --help' for its flags.
";

/// Complete usage for one command; the command registry selects the matching constant.
pub(crate) const LIST: &str = "\
myrlet list tasks [--status <s>] [--parent-task-id <id>] [--space <id>] [--claimed-worker-id <worker-id>] [--owner-worker-id <worker-id>] [--limit <n>] [--cursor <c>]
myrlet list workers
myrlet list spaces
myrlet list prompts
myrlet list capabilities
myrlet list devices [--local]

List Hub resources. Tasks are newest-first; filters combine with AND and --cursor continues from a prior page's nextCursor.
Credential: Owner or Admin; `list capabilities` accepts any authenticated tier; `list devices` needs Admin, or Local Root with --local.
";
pub(crate) const SHOW: &str = "\
myrlet show <task-id>
myrlet show worker:<id>
myrlet show space:<id>
myrlet show prompt:<scope>
myrlet show policy

Show one Task, Worker, Space, scoped Prompt, or the Worker approval policy.
Credential: Worker, Owner, or Admin for a Task; Owner or Admin for a Worker, Space, Prompt, or the policy.
";
pub(crate) const DOWNLOAD: &str = "\
myrlet download <task-id> <artifact-id> --output <path>

Download one confirmed Artifact's exact bytes. The metadata comes from Task detail; the bytes
stream to a temporary file beside --output, are verified against the confirmed byte count and
SHA-256, and are published without overwriting an existing destination. --json prints a compact
receipt; Artifact bytes never reach stdout.
Credential: Worker, Owner, or Admin; the Task must be fully readable.
";
pub(crate) const CREATE: &str = "\
myrlet create space:<id> --name <name>
myrlet create capability:<name> --description <text>
myrlet create task --title <t> [--prompt <p>] [--space <id>] [--repeat] [--idempotency-key <key>]
myrlet create webtoken --local
myrlet create password --local

Create a Space, a capability name, a draft Task, the initial Web Admin Token, or the
initial Web login passphrase.
A draft Task is visible and editable but never authorized for execution; release it with `myrlet trigger <task-id>`. --repeat makes the manual trigger create one successor draft in the same transaction.
`create password` reads the passphrase twice from the controlling terminal with echo disabled; it never accepts a passphrase argument. A mismatch, interrupted input, or absent terminal changes nothing.
Credential: Admin for space/capability; Owner or Admin for task; Local Root with --local for webtoken or password. `create prompt:<scope>` is a usage error: a scope's Prompt slot already exists and is written with `update prompt:<scope> --file <path>`.
";
pub(crate) const UPDATE: &str = "\
myrlet update <task-id> [--title <t>] [--prompt <p>] [--space <id>] [--depends-on <id>]... [--capability <name>]... [--clear-capabilities] [--preferred-worker-id <worker-id>] [--clear-preferred-worker] [--preferred-role <role>] [--clear-preferred-role] [--preferred-executor-kind claude|codex|pi|process] [--clear-preferred-executor-kind] [--completion-policy auto|manual] [--file <update.json>] [--idempotency-key <key>]
myrlet update worker:<id> [--permission-tier worker|owner] [--name <t>] [--role <r>]...
myrlet update space:<id> --name <name>
myrlet update prompt:<scope> --file <path>
myrlet update policy --auto-approve <bool>

Edit an unclaimed Task, a Worker's attributes, a Space name, one scope's Prompt, or the Worker approval policy.
Credential: Owner or Admin for a Task; Admin for a Worker, Space, Prompt, or the policy.
";
pub(crate) const DELETE: &str = "\
myrlet delete space:<id>
myrlet delete prompt:<scope>
myrlet delete capability:<name>

Delete an unreferenced Space, one scope's Prompt, or a capability name.
Credential: Admin.
";
pub(crate) const SUBMIT: &str = "\
myrlet submit [--idempotency-key <key>] --title <t> --prompt <p> [--parent-task-id <id>] [--source-task-id <id>] [--space <id>] [--depends-on <id>]... [--tag <tag>]... [--capability <name>]... [--input <json>] [--expected-output <json>] [--ref <string>]... [--preferred-worker-id <worker-id>] [--preferred-role <role>] [--preferred-executor-kind claude|codex|pi|process] [--preferred-model <model>] [--timeout-seconds <n>] [--completion-policy auto|manual]
myrlet submit --file <def.json> [--idempotency-key <key>]

Submit a Task inline or from a full TaskDefinition. Every claimed Harness-backed Task starts a fresh native Session in its own per-Task directory.
Credential: Owner or Admin.
";
pub(crate) const IMPORT: &str = "\
myrlet import --file <bundle> [--idempotency-key <key>]
myrlet import worker --file <path>
myrlet import worker --stdin

Submit up to 100 Tasks from a Bundle atomically, or store a complete Worker credential document.
Worker credential import takes exactly one source, validates the document, takes the Worker's
Instance Lock, and writes worker/credentials.json atomically with owner-only permissions.
Credential: Owner or Admin for a Bundle; none for import worker.
";
pub(crate) const CHECK: &str = "\
myrlet check config

Validate $MYRLET_HOME/worker/worker.yaml with the same schema and rules as Worker startup.
The check is read-only and offline: it does not read credentials, take the Worker lock, resolve
executor binaries or Session directories, or contact the Hub.
Credential: none.
";
pub(crate) const PAIR: &str = "\
myrlet pair [--hub-url <url>] [--worker-id <worker-id>]

Pair this Worker with a one-time enrollment code read from stdin. When worker.yaml exists it
supplies the default Hub URL and private-CA bundle; --hub-url supplies the Hub before the file
exists. The Worker Instance Lock is held while pairing, so a running daemon refuses the write.
Credential: none; the enrollment code is never accepted as a command argument or printed.
";
pub(crate) const RETRY: &str = "\
myrlet retry <task-id> [--idempotency-key <key>]

Submit a new Task with the same definition and sourceTaskId = <task-id>; never cancels or replaces the source.
Credential: Owner or Admin.
";
pub(crate) const TRIGGER: &str = "\
myrlet trigger <task-id> [--idempotency-key <key>]

Manually release an existing draft Task under the same Task ID. The complete executable definition is validated; when every dependency is finished the Task becomes queued, otherwise held. A repeat draft also creates exactly one editable successor draft, reported as nextDraftId. A non-draft, terminal, or already released Task cannot be triggered.
Credential: Owner or Admin.
";
pub(crate) const CANCEL: &str = "\
myrlet cancel <task-id> [--reason <text>] [--idempotency-key <key>]

Cancel a non-terminal Task.
Credential: Owner or Admin.
";
pub(crate) const FINISH: &str = "\
myrlet finish <task-id> [--idempotency-key <key>]

Finish a coordination-only Task that was never claimed.
Credential: Owner or Admin.
";
pub(crate) const TAKE: &str = "\
myrlet take <task-id> [--idempotency-key <key>]

Take ownership of a Task; emits task.owner_changed.
Credential: Owner or Admin.
";
pub(crate) const TREE: &str = "\
myrlet tree <task-id> [--direction ancestors|descendants] [--max-depth <n>] [--limit <n>]

Read bounded ancestors or descendants.
Credential: Worker, Owner, or Admin.
";
pub(crate) const ACTIVITY: &str = "\
myrlet activity <task-id> [--after <seq>] [--limit <n>]

Read one Task's ordered Activity timeline.
Credential: Worker, Owner, or Admin.
";
pub(crate) const ELIGIBILITY: &str = "\
myrlet eligibility <task-id>

Explain whether a Task is claimable now and which unfinished prerequisites block it.
Credential: Worker, Owner, or Admin.
";
pub(crate) const APPEND: &str = "\
myrlet append <task-id> --message <text> [--steer] [--request-id <id>]

Hand a follow-up message (default) or native steering (--steer) to the live execution; accepted never means consumed.
A manual Task that is idle accepts a follow-up as the next turn in the same native Session.
Credential: Owner or Admin.
";
pub(crate) const CLOSE: &str = "\
myrlet close <task-id> [--request-id <id>]

Gracefully close a live dispatched interactive execution: it finishes the current turn and
any accepted follow-ups, then closes. Accepted means the drain request was latched, not
Finish. Exits 1 unless accepted; repeat an uncertain request with the same --request-id.
Credential: Owner or Admin.
";
pub(crate) const WATCH: &str = "\
myrlet watch [--cursor <seq>] [--limit <n>]
myrlet watch <task-id>... [--timeout <seconds>]

Without targets, follow the Hub Snapshot and event stream until --limit is reached or the process is stopped.
With one or more bare Task IDs, wait until ANY named Task is finished or cancelled. A target
already terminal at startup returns immediately. --timeout (1..86400 seconds) bounds the whole
wait, including reads and reconnects; reaching it exits 8. A missing or forbidden target is fatal.
Credential: Owner or Admin.
";
pub(crate) const STATS: &str = "\
myrlet stats

Read the Hub operations overview: online/offline/pending Workers, Task counts per status, and the queued backlog.
Credential: Owner or Admin.
";
pub(crate) const CONTEXT: &str = "\
myrlet context <task-id>

Print the complete claim-captured Context as Markdown, or the structured context object with --json.
Credential: none; uses the Worker control socket.
";
pub(crate) const PROGRESS: &str = "\
myrlet progress <task-id>

Ask the Worker to reconcile the Harness-written progress.json.
Credential: none; uses the Worker control socket.
";
pub(crate) const RESULT: &str = "\
myrlet result <task-id>
myrlet result <task-id> --check
myrlet result <task-id> --status

Reconcile the Hub Result copy now, request advisory feedback, or compare local and Hub copies without writing.
Credential: none; uses the Worker control socket.
";
pub(crate) const ATTACH: &str = "\
myrlet attach <task-id> <path>

Stage one local file and register it as an Artifact; a relative path resolves against the current directory.
Credential: none; uses the Worker control socket.
";
pub(crate) const DETACH: &str = "\
myrlet detach <task-id> <artifact-id>

Remove one pending or confirmed Artifact.
Credential: none; uses the Worker control socket.
";
pub(crate) const LINK: &str = "\
myrlet link <task-id> <url> [--title <title>]

Register one external HTTP(S) Link; Myrlet never fetches it.
Credential: none; uses the Worker control socket.
";
pub(crate) const UNLINK: &str = "\
myrlet unlink <task-id> <link-id>

Remove one Link.
Credential: none; uses the Worker control socket.
";
pub(crate) const DONE: &str = "\
myrlet done <task-id>

Report that the Harness finished and request Result reconciliation. Finish is
reported only when the Worker observes execution end.
Credential: none; uses the Worker control socket.
";
pub(crate) const LOGIN: &str = "\
myrlet login

Start Device Authorization, show the request ID/user code/verification URL, poll, and store the one-time credential at $MYRLET_HOME/credentials.json (0600).
Credential: none.
";
pub(crate) const LOGOUT: &str = "\
myrlet logout

Clear the local Admin credential file; does not revoke the server-side credential.
Credential: none.
";
pub(crate) const WHOAMI: &str = "\
myrlet whoami

Show the stored Admin credential's Hub origin and credential ID without sending it.
Credential: none.
";
pub(crate) const ENROLL: &str = "\
myrlet enroll [--ttl-seconds <n>] [--suggested-worker-id <worker-id>]

Issue a one-time Worker pairing code; --suggested-worker-id supplies a default Worker ID when pairing omits one.
Credential: Admin.
";
pub(crate) const APPROVE: &str = "\
myrlet approve worker:<id>
myrlet approve device:<request-id> [--local]

Admit a pending Worker to scheduling, or approve one pending Device Authorization request.
Credential: Admin; Local Root with --local for a device request.
";
pub(crate) const DENY: &str = "\
myrlet deny device:<request-id> [--local]

Deny one pending Device Authorization request.
Credential: Admin; Local Root with --local.
";
pub(crate) const ROTATE: &str = "\
myrlet rotate worker:<id>
myrlet rotate webtoken [--local]
myrlet rotate password --local

Rotate a Worker credential, replace the shared Web Admin Token and print it once, or
replace the Web login credential with a chosen passphrase.
`rotate password` reads the passphrase twice from the controlling terminal with echo disabled and replaces either the current token or passphrase; every existing browser session is signed out. It never accepts a passphrase argument.
Credential: Admin; Local Root with --local for webtoken or password.
";
pub(crate) const REVOKE: &str = "\
myrlet revoke worker:<id>
myrlet revoke credential:<credential-id> [--local]
myrlet revoke --all --local

Revoke a Worker credential, one Admin CLI credential, or every remote Admin credential (and clear the Web token).
Credential: Admin; Local Root with --local for credential or --all.
";
