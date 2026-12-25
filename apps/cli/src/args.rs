//! Command-line grammar declared with clap derive.
//!
//! clap owns tokenizing, flags, conflicts, help, and typo suggestions. This module keeps
//! only what clap cannot express: typed locators ([`Target`]) and the cross-field domain
//! rules that turn one parsed verb into a validated [`Command`]. Every command is one English
//! word; a bare target is a Task ID and other resources use a typed locator such as
//! `worker:<id>`, `space:<id>`, `prompt:<id>`, `capability:<name>`, `credential:<id>`,
//! `schedule:<id>`, `policy`, `webtoken`, or `password`.

use clap::{Args, CommandFactory, Parser, Subcommand};
use protocol::TaskTreeDirection;

use crate::CliError;

mod command;
mod locator;
mod resolve;
mod resource;
mod task;

pub use command::{
    AnswerCommand, AuthCommand, ChatCommand, ChatListCommand, ChatPostCommand, Command,
    CompletionShell, CreateCommand, DeleteCommand, DownloadCommand, DownloadTarget, ExportCommand,
    ExportFormat, ListCommand, McpConfigClient, ShowCommand, TasksCommand, UpdateCommand,
    WorkerConfigExecutor, WorkerConfigExecutorModels, WorkerConfigUpdate,
};
use locator::{
    canonical_space, canonical_task, task_target, tokens, webhook_id, worker_id, Target,
};

/// Default Hub base URL when `MYRLET_HUB_URL` is unset.
pub const DEFAULT_HUB_URL: &str = "http://127.0.0.1:4140";

const AFTER_HELP: &str = "\
Targets: a bare target is a Task ID; other resources use worker:<id>, space:<id>,
prompt:hub | prompt:space:<id> | prompt:worker:<id> | prompt:<key>, role:<name>,
doc:hub:memory | doc:space:<id>:board | doc:space:<id>:memory,
capability:<name>, credential:<id>, schedule:<id>, webhook:<id>, event-subscription:<id>,
message:<id>, policy, settings, webtoken, or password. --local selects Hub-local Root and
never uses HTTP. Results go to stdout; diagnostics go to stderr.

Examples:
  myrlet list tasks --status idle
  myrlet show <task-id> --round 2
  myrlet rounds <task-id>
  myrlet show prompt:hub
  myrlet show prompt:review
  myrlet show role:pr-reviewer
  myrlet show settings
  myrlet update settings --mcp-mode light_actions
  myrlet update prompt:space:myrlet --file prompts/spaces/myrlet.md
  myrlet show doc:space:myrlet:board
  myrlet update doc:hub:memory --file memory.md --expected-revision 0
  myrlet context <task-id>
  myrlet attach <task-id> report.pdf
  printf '%s\\n' \"$code\" | myrlet pair --hub-url https://myrlet.example.com
  myrlet done <task-id>
  myrlet done <task-id> --close

Environment:
  MYRLET_HUB_URL       Hub base URL (default http://127.0.0.1:4140)
  MYRLET_ADMIN_TOKEN   optional Admin override; never grants Local Root
  MYRLET_CREDENTIAL_MODE  set to `worker` by a launching Worker; uses only that Worker credential
  MYRLET_HUB_CA_FILE   optional additional PEM CA bundle
  MYRLET_HOME          credentials and local control sockets

Exit codes: 0 success, 1 runtime error, 2 usage error, 8 watch wait timeout.";

/// Myrlet Hub CLI for humans and Owner Agents
#[derive(Parser)]
#[command(
    name = "myrlet",
    version,
    after_help = AFTER_HELP,
    disable_help_subcommand = true,
    arg_required_else_help = false
)]
struct Cli {
    /// Write one JSON result to stdout and JSON errors to stderr
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    verb: Verb,
}

/// A bare Task ID and an optional idempotency key.
#[derive(Args)]
struct TaskKey {
    #[arg(value_parser = task_target)]
    task_id: String,
    /// Key that makes a retried request safe; generated when omitted
    #[arg(long)]
    idempotency_key: Option<String>,
}

/// A bare Task ID handled by the Worker control socket.
#[derive(Args)]
struct LocalTask {
    #[arg(value_parser = task_target)]
    task_id: String,
}

/// A bare Task ID for `done`, with an optional graceful Close request.
#[derive(Args)]
struct DoneTask {
    #[arg(value_parser = task_target)]
    task_id: String,
    /// After reconciling the Result, request graceful Close of this Worker's live execution
    #[arg(long)]
    close: bool,
}

#[derive(Subcommand)]
enum Verb {
    /// Run the built-in stdio MCP (Model Context Protocol) JSON-RPC 2.0 server
    ///
    /// Reads newline-delimited JSON-RPC requests on standard input and writes only MCP
    /// protocol frames to standard output; diagnostics go to standard error. Tools reuse
    /// the existing Hub URL, credential selection, and server-side authorization.
    ///
    /// Credential: the selected Worker, Owner, or Admin credential for each tool call.
    Mcp {
        #[command(subcommand)]
        command: Option<McpVerb>,
    },
    /// Print package version and embedded git revision when available
    ///
    /// Read-only; never contacts the Hub, reads credentials, or requires MYRLET_HOME.
    ///
    /// Credential: none.
    Version,
    /// Run read-only local and Hub diagnostics
    ///
    /// Reports the selected credential identity and validated permission tier (never the
    /// secret itself), Hub `/v1/health` connectivity and round-trip latency, local clock
    /// skew against the Hub response `Date` header, local `worker.yaml` validity and Executor
    /// executability (when present), and `MYRLET_HOME` permissions.
    ///
    /// Credential: none required; the selected Worker, Owner, or Admin credential is validated read-only when present.
    Doctor,
    /// Print a shell completion script for zsh, bash, or fish
    ///
    /// Writes the generated script to stdout. Read-only and offline: never contacts the Hub
    /// or reads credentials. Does not support `--json`.
    ///
    /// Credential: none.
    Completions {
        /// Target shell
        #[arg(value_parser = tokens(&["zsh", "bash", "fish"], completion_shell))]
        shell: CompletionShell,
    },
    /// List tasks, messages, workers, spaces, prompts, roles, capabilities, schedules, webhooks, event-subscriptions, or webhook-deliveries
    #[command(subcommand, arg_required_else_help = false)]
    List(ListCommand),
    /// Show one Task, one Round, worker:<id>, message:<id>, space:<id>, prompt:<id>, role:<name>, doc:<id>, schedule:<id>, webhook:<id>, policy, or settings
    ///
    /// A prompt or document prints its Markdown, or the full record with --json.
    /// `--round <n>` prints that Round's summary, latest Progress, and Result.
    /// `space:<id> --grants` lists that Space's explicit Worker grants for Owner/Admin.
    /// `doc:<id> --revisions` lists retained prior revisions; `--revision <n>` prints one.
    ///
    /// Credential: Worker, Owner, or Admin for a Task or Space; Owner or Admin for an Inbox message; Owner or Admin otherwise (document targets require Owner-tier or Admin).
    Show {
        /// <task-id>, worker:<id>, message:<id>, space:<id>, prompt:<id>, role:<name>, doc:<id>, schedule:<id>, webhook:<id>, policy, or settings
        #[arg(value_parser = Target::parse)]
        target: Target,
        /// With a Task target, show this Round number
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
        round: Option<u32>,
        /// With a space:<id> target, list explicit Worker grants
        #[arg(long)]
        grants: bool,
        /// With a doc:<id> target, list retained prior revisions, newest first
        #[arg(long, conflicts_with = "revision")]
        revisions: bool,
        /// With a doc:<id> target, show one retained prior revision
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..), conflicts_with = "revisions")]
        revision: Option<u64>,
    },
    /// Download one confirmed Artifact, or the raw Harness stdout archive with --archive
    ///
    /// The bytes stream to a temporary file beside --output, are verified against the
    /// confirmed byte count and SHA-256, and are published without overwriting an existing
    /// destination. --json prints a compact receipt; downloaded bytes never reach stdout.
    /// With --archive, the Artifact ID is omitted and the response is fetched from
    /// GET /v1/tasks/:id/archive.
    ///
    /// Credential: Worker, Owner, or Admin; the Task must be fully readable.
    Download {
        #[arg(value_parser = task_target)]
        task_id: String,
        /// Confirmed Artifact ID; required unless --archive is given
        #[arg(required_unless_present = "archive", conflicts_with = "archive")]
        artifact_id: Option<String>,
        /// Download the raw Harness stdout archive instead of an Artifact
        #[arg(long, conflicts_with = "artifact_id")]
        archive: bool,
        /// Destination path; an existing file is never overwritten
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        output: String,
    },
    /// Write a consistent Hub backup archive (.tar.gz) of the Hub data root
    ///
    /// The Hub copies hub.sqlite through the SQLite Online Backup API from a separate
    /// read-only connection, so live writes proceed in WAL mode, then archives hub.sqlite,
    /// hub.yaml, archives/, artifacts/, and a manifest.json of sizes and SHA-256s.
    /// admin.sock and hub.lock are excluded. A relative --output resolves against the
    /// caller's cwd; the Hub service identity writes the destination, which must not exist.
    ///
    /// Credential: Hub-local Root with --local, on the Hub host as the OS administrator.
    Backup {
        /// Destination tar.gz path; an existing file is never overwritten
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        output: String,
        /// Run as Hub-local Root over hub/admin.sock
        #[arg(long)]
        local: bool,
    },
    /// Prune old terminal Task archives and expired idempotency keys, then reclaim SQLite space
    ///
    /// Deletes only `hub/archives/<taskId>.gz` files for `finished`, `failed`, or `cancelled`
    /// Tasks whose `terminalAtMs` is older than --older-than, stamps `pruned_at_ms`, and
    /// retains every metadata row. Expired `Idempotency-Key` rows are deleted at the fixed
    /// seven-day retention. Active Tasks, credentials, Spaces, Roles, Prompts, and Documents
    /// are never touched. The Hub then checkpoints the WAL and runs VACUUM to reclaim space.
    /// --dry-run reports eligible archive files, expired idempotency keys, and bytes without
    /// changing files or the database.
    ///
    /// Credential: Hub-local Root with --local, on the Hub host as the OS administrator.
    Prune {
        /// Delete only terminal Tasks whose terminal time is older than this duration (for example 30d, 24h, 30m)
        #[arg(long, value_name = "DURATION", value_parser = clap::builder::NonEmptyStringValueParser::new())]
        older_than: String,
        /// Report eligible archive files, idempotency keys, and bytes without changing anything
        #[arg(long)]
        dry_run: bool,
        /// Run as Hub-local Root over hub/admin.sock
        #[arg(long)]
        local: bool,
    },
    /// Restore one Hub backup archive into a stopped Hub directory
    ///
    /// Verifies manifest.json and every archived file's size and SHA-256, rejects unsafe
    /// paths, refuses target entries other than hub.lock unless --force is given, and
    /// refuses while the target's hub.lock is held. Restores hub.sqlite, hub.yaml,
    /// archives/, and artifacts/ into an existing private target directory, preserves the
    /// target owner/group, verifies the Myrlet schema and PRAGMA integrity_check read-only
    /// before enabling WAL mode, and keeps modes 0600/0700.
    ///
    /// Credential: Hub-local Root with --local, on the Hub host as the OS administrator.
    Restore {
        /// Backup archive (.tar.gz) to restore
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        input: String,
        /// Destination Hub directory (for example $MYRLET_HOME/hub)
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        target: String,
        /// Replace a non-empty target directory after checking hub.lock is not held
        #[arg(long)]
        force: bool,
        /// Run as offline Hub-local Root
        #[arg(long)]
        local: bool,
    },
    /// Export one Space as a JSONL or Markdown retrospective summary
    ///
    /// Reads only public Hub read endpoints; the output contains Tasks, Rounds, Usage,
    /// Links, Space Chat, and the Inbox summary, and never credentials or token material.
    /// The --output extension selects JSONL (.jsonl) or Markdown (.md); --format overrides it.
    /// --since <ms> keeps Tasks updated, Rounds started, or Space Chat messages created at
    /// or after the Unix-ms timestamp.
    ///
    /// Credential: Owner or Admin.
    Export {
        /// Space to export
        #[arg(long, value_name = "ID", value_parser = canonical_space)]
        space: protocol::SpaceId,
        /// Unix-ms lower bound on Task/Round/Space-Chat timestamps
        #[arg(long, value_name = "MS")]
        since: Option<i64>,
        /// Destination file; an existing file is never overwritten
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        output: String,
        /// Explicit output format: jsonl or markdown
        #[arg(long, value_name = "FORMAT", value_parser = tokens(&["jsonl", "markdown"], |raw| matches!(raw, "jsonl" | "markdown").then(|| raw.to_string())))]
        format: Option<String>,
    },
    /// Create a draft Task, Inbox message, space:<id>, capability:<name>, role:<name>, schedule, webhook:<id>, credential, webtoken, or password
    ///
    /// create task --title <t> saves a draft for manual release.
    /// create message --task-id <id> --message <text> [--intent notice|decision] [--choice <id>=<label>]...
    /// sends a notice (default) or an immutable decision request with up to 16 choices.
    /// create space:<id> --name <name>; create
    /// capability:<name> --description <text>; create schedule --name <n> --file <path>
    /// --next-trigger-at-ms <ms>; create credential --local; create webtoken --local; create
    /// password --local. A passphrase is read twice from the controlling terminal with echo disabled,
    /// never from an argument. Prompts are written with `update prompt:<id>`.
    ///
    /// Credential: Owner or Admin for task; Worker or Owner for message; Owner-tier Worker or
    /// Admin for schedule; Admin for space or capability; Local Root with --local for
    /// credential, webtoken, or password.
    Create(Box<resource::CreateArgs>),
    /// Edit a Task, message:<id> read state, worker:<id>, space:<id>, schedule:<id>, webhook:<id>, prompt:<id>, role:<name>, doc:<id>, the approval policy, or runtime settings
    ///
    /// update <task-id> edits an unclaimed Task; omitted fields stay unchanged and at least
    /// one edit is required. update worker:<id> sets --permission-tier or --name;
    /// update space:<id> sets --name, --grant-worker <id> --access read|collaborate,
    /// or --revoke-worker <id>; update prompt:<id> --file <path> creates or replaces the
    /// scope's Prompt; update doc:<id> --file <path> --expected-revision <n> replaces a
    /// coordinator Document; update schedule:<id> edits the Schedule record; update policy
    /// --auto-approve <bool>. update settings edits runtime archiveRetentionDays or Remote MCP
    /// mode/allowAdminToken/OAuth allowlists without restarting the Hub. update message:<id> sets the Admin-only shared read marker or
    /// withdraws the sending Worker's own unanswered decision request.
    ///
    /// Credential: Owner or Admin for a Task, schedule, or Document; Admin for read state, settings, and other
    /// non-Task targets; the originating sending Worker for Inbox withdrawal.
    Update(Box<resource::UpdateArgs>),
    /// Answer one Inbox decision request and forward the response to the originating Task
    ///
    /// Records one durable answer (a supported choice ID or nonblank free text) and forwards
    /// it once through the existing Task append control path. Exit 0 means the answer was
    /// recorded; inspect appendResult for the Task Append outcome, which never proves the
    /// requested work happened.
    ///
    /// Credential: Owner-tier Worker or Admin.
    Answer {
        /// message:<id>
        #[arg(value_parser = Target::parse)]
        target: Target,
        /// Choice ID offered by the decision request
        #[arg(
            long,
            allow_hyphen_values = true,
            help_heading = "Answer",
            conflicts_with = "text"
        )]
        choice_id: Option<String>,
        /// Nonblank free-text answer up to 60 KiB
        #[arg(
            long,
            allow_hyphen_values = true,
            help_heading = "Answer",
            conflicts_with = "choice_id"
        )]
        text: Option<String>,
        /// Key that makes a retried answer safe; generated when omitted
        #[arg(long)]
        idempotency_key: Option<String>,
    },
    /// Post to or read a Space Chat timeline ("collaboration.md#space-chat-and-unified-messages")
    ///
    /// chat post --space <id> [--from-task <id>] --message <text> [--intent notice|decision] [--choice <id>=<label>]...
    /// chat list --space <id> [--limit <n>] [--before <cursor>]
    ///
    /// Credential: a Task sender needs an active claim and Space collaborate authority;
    /// Owner-tier Workers and Admin may post standalone; any Space reader may list.
    Chat {
        #[command(subcommand)]
        command: ChatVerb,
    },
    /// Owner Task management primitives
    ///
    /// `owner brief` prints one compact cross-Space operational snapshot for an Owner
    /// Agent: connected and offline Workers with slot usage, operational Tasks grouped by
    /// Space, pending unanswered Inbox decisions, recent `@owner`/`@admin` Space Chat
    /// messages, and pointers to each Space's `doc:space:<id>:memory` and
    /// `doc:space:<id>:board`.
    ///
    /// Credential: Owner or Admin.
    Owner {
        #[command(subcommand)]
        command: OwnerVerb,
    },
    /// Test outbound webhook connectivity
    ///
    /// webhook test <id> sends one signed `webhook.test` event to the configured webhook
    /// and reports the target HTTP status code, elapsed latency, and coarse error. It makes
    /// one attempt with no retries and also works for a disabled entry.
    ///
    /// Credential: Admin.
    Webhook {
        #[command(subcommand)]
        command: WebhookVerb,
    },
    /// Delete space:<id>, prompt:<id>, role:<name>, capability:<name>, schedule:<id>, webhook:<id>, or event-subscription:<id>
    ///
    /// Credential: Admin, or Owner-tier for schedule:<id>.
    Delete {
        /// space:<id>, prompt:<id>, role:<name>, capability:<name>, schedule:<id>, webhook:<id>, or event-subscription:<id>
        #[arg(value_parser = Target::parse)]
        target: Target,
        /// Key that makes a retried Schedule deletion safe; generated when omitted
        #[arg(long)]
        idempotency_key: Option<String>,
    },
    /// Submit a Task inline (--title/--prompt) or from a TaskDefinition (--file)
    ///
    /// Every claimed Harness-backed Task starts a fresh native Session.
    ///
    /// Credential: Owner or Admin.
    Submit(Box<task::SubmitArgs>),
    /// Submit up to 100 Tasks from a JSON/YAML --file Bundle, or store a Worker credential
    ///
    /// Credential: Owner or Admin for a Bundle submission; none for --dry-run or import worker.
    #[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
    Import {
        /// Task Bundle JSON or YAML file
        #[arg(long, required = true)]
        file: Option<String>,
        /// Template variable KEY=VALUE for {key} and {{key}} placeholders (repeatable)
        #[arg(long = "var", value_name = "KEY=VALUE")]
        variables: Vec<String>,
        /// Validate, expand, and order the Bundle without contacting the Hub
        #[arg(long)]
        dry_run: bool,
        /// Key that makes a retried import safe; generated when omitted
        #[arg(long)]
        idempotency_key: Option<String>,
        #[command(subcommand)]
        worker: Option<ImportWorker>,
    },
    /// Validate worker.yaml offline: check config
    #[command(subcommand, arg_required_else_help = false)]
    Check(CheckTarget),
    /// Redeem an enrollment code from stdin and store the Worker credential
    ///
    /// An existing worker.yaml supplies the default Hub URL and private CA; --hub-url
    /// supplies the Hub before it exists. The Worker Instance Lock refuses the write while the
    /// daemon runs.
    ///
    /// Credential: none; the enrollment code is never an argument and never printed.
    Pair {
        #[arg(long, value_name = "URL")]
        hub_url: Option<String>,
        #[arg(long, value_name = "WORKER_ID", value_parser = worker_id)]
        worker_id: Option<String>,
    },
    /// Manually release an existing draft Task under the same Task ID
    ///
    /// The Task becomes queued when every dependency condition is satisfied, otherwise held.
    ///
    /// Credential: Owner or Admin.
    Trigger(TaskKey),
    /// Cancel a non-terminal Task
    ///
    /// Credential: Owner or Admin.
    Cancel {
        #[command(flatten)]
        key: TaskKey,
        #[arg(long, allow_hyphen_values = true)]
        reason: Option<String>,
    },
    /// Submit a new Task with the same definition and sourceTaskId
    ///
    /// Never cancels or replaces the source.
    ///
    /// Credential: Owner or Admin.
    Retry(TaskKey),
    /// Take ownership of a Task
    ///
    /// Credential: Owner or Admin.
    Take(TaskKey),
    /// Bounded ancestors or descendants of a Task
    ///
    /// Credential: Worker, Owner, or Admin.
    Tree {
        #[arg(value_parser = task_target)]
        task_id: String,
        #[arg(long, default_value = "descendants", value_parser = tokens(&["ancestors", "descendants"], direction))]
        direction: TaskTreeDirection,
        #[arg(long, value_name = "N")]
        max_depth: Option<u8>,
        #[arg(long, value_name = "N")]
        limit: Option<usize>,
    },
    /// The Task's ordered Activity timeline
    ///
    /// Credential: Worker, Owner, or Admin.
    Activity {
        #[arg(value_parser = task_target)]
        task_id: String,
        #[arg(long, value_name = "SEQ")]
        after: Option<u64>,
        #[arg(long, value_name = "N")]
        limit: Option<usize>,
    },
    /// The Task's durable Rounds, ascending
    ///
    /// Credential: Worker, Owner, or Admin.
    Rounds {
        #[arg(value_parser = task_target)]
        task_id: String,
        /// Resume after this Round number
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
        after: Option<u32>,
        /// Page size (default 20, maximum 100)
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..=100))]
        limit: Option<u32>,
    },
    /// Whether a Task is claimable now and which prerequisites block it
    ///
    /// Credential: Worker, Owner, or Admin.
    Eligibility {
        #[arg(value_parser = task_target)]
        task_id: String,
    },
    /// Steer the active native turn of a live Task, or start the next Round from idle
    ///
    /// Running input always uses the Harness-native Steer; there is no mode choice, and
    /// neither the Worker nor the Hub buffers, replays, or deliberately downgrades it to a
    /// later turn. Claude Code's native priority-next queue may continue in the next native
    /// turn of the same Session/Round if the active turn ends first. Accepted means the Harness
    /// accepted the Steer, never that the turn consumed it or started a new Round. An idle
    /// manual Task accepts the input as the next Round. Exits 1 unless accepted; repeat an
    /// uncertain request with the same --request-id.
    ///
    /// Credential: Owner, Admin, or Worker with collaborate on the Task's Space.
    Append {
        /// Bare Task ID
        #[arg(value_parser = Target::parse)]
        target: Target,
        #[arg(long, allow_hyphen_values = true)]
        message: String,
        /// Correlation ID (default: fresh)
        #[arg(long, value_name = "ID", value_parser = task::request_id)]
        request_id: Option<String>,
        /// Match the open Round while running or the last settled Round while idle.
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
        after_round: Option<u32>,
        /// Task only. Wait for the Round this input actually affects, correlated by request id.
        #[arg(long)]
        wait: bool,
        /// Task only. Whole-wait bound for --wait in seconds (default 300).
        #[arg(long, value_name = "SECONDS", requires = "wait",
              value_parser = clap::value_parser!(u64).range(1..=86_400))]
        timeout: Option<u64>,
    },
    /// Gracefully close a live execution, draining accepted work first
    ///
    /// Accepted means the drain request was latched, not Finish. Exits 1 unless accepted;
    /// repeat an uncertain request with the same --request-id.
    ///
    /// Credential: Owner, Admin, or Worker with collaborate on the Task's Space.
    Close {
        #[arg(value_parser = task_target)]
        task_id: String,
        /// Correlation ID (default: fresh)
        #[arg(long, value_name = "ID", value_parser = task::request_id)]
        request_id: Option<String>,
    },
    /// Interrupt the active native turn of a live Task, preserving its Execution and Session
    ///
    /// An already-idle Task is an idempotent success. Resume with `myrlet append`.
    ///
    /// Credential: Owner, Admin, or Worker with collaborate on the Task's Space.
    Pause {
        #[arg(value_parser = task_target)]
        task_id: String,
        /// Correlation ID (default: fresh)
        #[arg(long, value_name = "ID", value_parser = task::request_id)]
        request_id: Option<String>,
    },
    /// Follow the Hub event stream, or wait for Tasks, the fleet, the Inbox, or attention to change
    ///
    /// Without targets or a wait condition, follow the Snapshot and event stream until
    /// --limit events. With up to 64 bare Task IDs, wait until any named Task is terminal
    /// (finished, failed, or cancelled), with --until idle until it is actionable idle, with --until settled until a
    /// new Round settles, or with --round <n> until that Round is durably settled. With no
    /// Task IDs, --until idle, --until settled, --until inbox, --until any, --until attention,
    /// or --round <n> waits on the visible fleet, Inbox, or high-signal attention signals;
    /// --space scopes --until attention Space Chat mention polling; --after supplies the Inbox
    /// cursor for inbox/any (Admin and Owner-tier Worker credentials share Inbox visibility).
    /// --after-event resumes the Hub event stream from a previously observed eventSeq for the
    /// global stream and --until attention, settled, or any; optional --epoch carries the saved
    /// epochId so a restarted Hub can report resyncRequired. --until attention attaches the live
    /// high-signal event stream as an immediate wake hint and falls back to polling when it is
    /// unavailable. --json events include eventSeq and epochId. --timeout bounds the whole wait
    /// and reaching it exits 8.
    ///
    /// Credential: Owner or Admin.
    Watch {
        #[arg(value_parser = task_target)]
        task_ids: Vec<String>,
        /// Events to print before exiting (global stream only)
        #[arg(long, value_name = "N", conflicts_with_all = ["task_ids", "until", "round", "after", "timeout"])]
        limit: Option<usize>,
        /// Wait for actionable Idle, a Round settlement, an Inbox message, either wake, or high-signal attention
        #[arg(long, value_name = "CONDITION",
              value_parser = tokens(&["idle", "settled", "inbox", "any", "attention"], |raw| {
                  matches!(raw, "idle" | "settled" | "inbox" | "any" | "attention").then(|| raw.to_string())
              }))]
        until: Option<String>,
        /// Space whose Space Chat mentions `--until attention` polls (default: all visible Spaces)
        #[arg(long, value_name = "ID", value_parser = canonical_space)]
        space: Option<protocol::SpaceId>,
        /// Wait for this Round to be durably settled
        #[arg(long, value_name = "N", conflicts_with = "until",
              value_parser = clap::value_parser!(u32).range(1..))]
        round: Option<u32>,
        /// Inbox cursor to wait after (opaque createdAtMs:messageId cursor)
        #[arg(long, value_name = "CURSOR")]
        after: Option<String>,
        /// Resume the Hub event stream after this eventSeq (global stream and
        /// --until attention, settled, or any)
        #[arg(long, value_name = "SEQ", value_parser = clap::value_parser!(u64))]
        after_event: Option<u64>,
        /// Previously observed event-stream epochId to pair with --after-event
        #[arg(long, value_name = "ID")]
        epoch: Option<String>,
        /// Whole-wait bound in seconds (targeted, fleet, or Inbox wait only)
        #[arg(long, value_name = "SECONDS",
              value_parser = clap::value_parser!(u64).range(1..=86_400))]
        timeout: Option<u64>,
    },
    /// Read-only Hub operations overview, or usage and latency analytics with --usage
    ///
    /// --usage reports Task terminal-state counts, total Rounds, token totals and cache hit
    /// rate, settled-Round duration percentiles, and a per-Worker breakdown. --space and
    /// --since filter the Task cohort; --since accepts a duration such as 24h or an
    /// RFC3339 timestamp.
    ///
    /// Credential: Owner or Admin.
    Stats {
        /// Report usage and latency analytics
        #[arg(long)]
        usage: bool,
        /// Restrict analytics to one Space
        #[arg(long, value_name = "ID", value_parser = canonical_space, requires = "usage")]
        space: Option<protocol::SpaceId>,
        /// Lower bound on Task creation time: a positive duration (for example 24h) or an RFC3339 timestamp
        #[arg(long, value_name = "WHEN", requires = "usage")]
        since: Option<String>,
    },
    /// Print the complete claim-captured Context as Markdown
    ///
    /// --json prints the structured context object.
    ///
    /// Credential: none; uses the Worker control socket.
    Context(LocalTask),
    /// Ask the Worker to reconcile the current Round's progress.json
    ///
    /// The Worker resolves the open Round and reads
    /// $MYRLET_HOME/worker/tasks/<task-id>/rounds/<number>/progress.json.
    ///
    /// Credential: none; uses the Worker control socket.
    Progress(LocalTask),
    /// Reconcile the Task Result copy; --check for advice, --status to compare
    ///
    /// The Task-wide result.md is appended to or replaced through the local file, then
    /// reconciled with `myrlet result`.
    ///
    /// Credential: none; uses the Worker control socket.
    Result {
        #[arg(value_parser = task_target)]
        task_id: String,
        /// Advisory feedback on result.md; never blocks
        #[arg(long, conflicts_with = "status")]
        check: bool,
        /// Compare local and Hub copies without writing
        #[arg(long)]
        status: bool,
    },
    /// Stage a local file as an Artifact; a relative path resolves against the cwd
    ///
    /// Credential: none; uses the Worker control socket.
    Attach {
        #[arg(value_parser = task_target)]
        task_id: String,
        path: String,
    },
    /// Remove one pending or confirmed Artifact
    ///
    /// Credential: none; uses the Worker control socket.
    Detach {
        #[arg(value_parser = task_target)]
        task_id: String,
        artifact_id: String,
    },
    /// Register one external HTTP(S) Link
    ///
    /// Myrlet never fetches it.
    ///
    /// Credential: none; uses the Worker control socket.
    Link {
        #[arg(value_parser = task_target)]
        task_id: String,
        url: String,
        #[arg(long)]
        title: Option<String>,
    },
    /// Remove one Link
    ///
    /// Credential: none; uses the Worker control socket.
    Unlink {
        #[arg(value_parser = task_target)]
        task_id: String,
        link_id: String,
    },
    /// Harness finished; request Result reconciliation, optionally --close for graceful Close
    ///
    /// With --close, the Worker first reconciles the Task Result and then latches the same
    /// graceful Close path used by `close` for this Worker's claimed execution. It drains the
    /// current Round and never force-kills an active turn; it is idempotent when the Task is
    /// already closing or terminal. Finish is still reported only when the Worker observes
    /// execution end.
    ///
    /// Credential: none; uses the Worker control socket.
    Done(DoneTask),
    /// Claim the next eligible queued Task or one explicit Task as a pull Worker
    ///
    /// Works directly over Hub HTTP with worker/credentials.json and no local Worker daemon.
    /// Opens Round 1 immediately so progress, result, attach, link, settle, finish, and fail
    /// operate on the claimed Task. With no Task ID, claims the highest-priority eligible
    /// queued Task; prints no Task when none is eligible.
    ///
    /// Credential: Worker (worker/credentials.json bound to MYRLET_HUB_URL).
    Claim {
        /// Explicit Task ID; omitted claims the next eligible queued Task
        #[arg(value_parser = task_target)]
        task_id: Option<String>,
        /// Local Slot ID (`slot-1` … `slot-256`, default `slot-1`)
        #[arg(long, value_name = "SLOT")]
        slot: Option<String>,
        /// Capability provided by this pull Worker (repeatable)
        #[arg(long = "capability", value_name = "NAME")]
        capability: Vec<String>,
        /// Executor kind for the claim (claude, codex, pi, acp, process)
        #[arg(long, value_name = "KIND",
              value_parser = tokens(&["claude", "codex", "pi", "acp", "process"], protocol::ExecutorKind::parse))]
        executor: Option<protocol::ExecutorKind>,
    },
    /// Finish a pulled Task: settle the open Round idle and report Finish
    ///
    /// Credential: Worker (worker/credentials.json bound to MYRLET_HUB_URL).
    Finish {
        #[arg(value_parser = task_target)]
        task_id: String,
    },
    /// Fail a pulled Task: terminate the open Round or Task abnormally and report Finish
    ///
    /// Credential: Worker (worker/credentials.json bound to MYRLET_HUB_URL).
    Fail {
        #[arg(value_parser = task_target)]
        task_id: String,
        /// Bounded failure diagnostic recorded on a zero-Round termination
        #[arg(long, value_name = "TEXT")]
        diagnostic: Option<String>,
    },
    /// Settle the open Round of a pulled Task as idle (keeps the claim attached)
    ///
    /// Credential: Worker (worker/credentials.json bound to MYRLET_HUB_URL).
    Settle {
        #[arg(value_parser = task_target)]
        task_id: String,
        /// Settle the open Round with reason idle
        #[arg(long)]
        idle: bool,
    },
    /// Store an Admin CLI credential issued by an authenticated Admin
    ///
    /// The secret is read from standard input (one line; no echo on a TTY), validated
    /// against the Hub, and persisted at $MYRLET_HOME/credentials.json (0600).
    ///
    /// Credential: the issued credential itself.
    Login {
        /// Hub URL to validate and bind the credential to (overrides MYRLET_HUB_URL)
        #[arg(long, value_name = "URL")]
        hub_url: Option<String>,
        /// Admin credential ID reported when the credential was issued (optional;
        /// derived from the Hub or a self-identifying token when omitted)
        #[arg(long, value_name = "ID")]
        credential_id: Option<String>,
    },
    /// Clear the local Admin credential (no server-side revoke)
    ///
    /// Credential: none.
    Logout,
    /// Show the stored credential's Hub origin and ID without sending it
    ///
    /// Credential: none.
    Whoami,
    /// Issue a one-time Worker pairing code
    ///
    /// --suggested-worker-id supplies a default Worker ID when pairing omits one.
    ///
    /// Credential: Admin.
    Enroll {
        #[arg(long, value_name = "N")]
        ttl_seconds: Option<u64>,
        #[arg(long, value_name = "WORKER_ID", value_parser = worker_id)]
        suggested_worker_id: Option<String>,
        /// Approve the newly paired Worker immediately for this single code
        #[arg(long)]
        auto_approve: bool,
    },
    /// Admit a pending worker:<id>
    ///
    /// Credential: Admin.
    Approve(LocalTarget),
    /// Rotate a worker:<id> credential, webtoken [--local], or password --local
    ///
    /// webtoken prints the new token once. password reads the passphrase twice from the
    /// controlling terminal with echo disabled. Both sign out every browser session.
    ///
    /// Credential: Admin; Local Root with --local for webtoken or password.
    Rotate(LocalTarget),
    /// Revoke worker:<id>, credential:<id> [--local], or --all --local
    ///
    /// --all revokes every remote Admin credential and clears the Web login credential.
    ///
    /// Credential: Admin; Local Root with --local for credential or --all.
    Revoke {
        #[arg(value_parser = Target::parse, required_unless_present = "all", conflicts_with = "all")]
        target: Option<Target>,
        /// Revoke every remote Admin credential (requires --local)
        #[arg(long)]
        all: bool,
        /// Run as Hub-local Root over hub/admin.sock
        #[arg(long)]
        local: bool,
    },
}

/// A typed target plus the Hub-local Root switch.
#[derive(Args)]
struct LocalTarget {
    #[arg(value_parser = Target::parse)]
    target: Target,
    /// Run as Hub-local Root over hub/admin.sock
    #[arg(long)]
    local: bool,
}

#[derive(Subcommand)]
enum McpVerb {
    /// Print a ready-to-paste stdio MCP client configuration snippet
    ///
    /// Read-only and offline: prints the resolved Hub URL and MYRLET_HOME for the
    /// selected client, and never reads or prints secrets or tokens.
    ///
    /// Credential: none.
    Config {
        /// Target MCP client: claude, codex, or cursor (default claude)
        #[arg(long, value_name = "CLIENT", default_value = "claude",
              value_parser = tokens(&["claude", "codex", "cursor"], mcp_client))]
        client: McpConfigClient,
    },
}

#[derive(Subcommand)]
enum ChatVerb {
    /// Post to Space Chat. Task mentions can start a new Round on an idle Task
    ///
    /// For a passive update, omit mentions and use bare IDs. Even in a notice,
    /// @task:<id>, @role:<name> and @<handle> use append in the same Space and can
    /// steer a running Task. @owner and @admin signal coordinator attention.
    /// Check deliveries for each target.
    ///
    /// Credential: Task sender needs an active claim and Space collaborate authority;
    /// Owner-tier Workers and Admin may post standalone.
    Post {
        /// Space whose timeline receives the message
        #[arg(long, value_name = "ID", value_parser = canonical_space)]
        space: protocol::SpaceId,
        /// Originating Task with an active claim (Task sender provenance)
        #[arg(long, value_parser = canonical_task)]
        from_task: Option<protocol::TaskId>,
        /// Message Markdown
        #[arg(long, allow_hyphen_values = true)]
        message: String,
        /// Explicit decision intent: notice (default) or decision
        #[arg(long, value_parser = tokens(
            &["notice", "decision"],
            |raw| matches!(raw, "notice" | "decision").then(|| raw.to_string()),
        ))]
        intent: Option<String>,
        /// Suggested decision choice as ID=LABEL (repeatable; requires --intent decision)
        #[arg(long = "choice", value_name = "ID=LABEL", allow_hyphen_values = true)]
        choices: Vec<String>,
        /// Key that makes a retried post safe; generated when omitted
        #[arg(long)]
        idempotency_key: Option<String>,
    },
    /// List newest Space Chat messages, newest first
    ///
    /// Credential: Admin, Owner-tier Worker, or Worker with read/collaborate on the Space.
    List {
        /// Space whose timeline is read
        #[arg(long, value_name = "ID", value_parser = canonical_space)]
        space: protocol::SpaceId,
        /// Page size (default 20, maximum 50)
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u8).range(1..=50))]
        limit: Option<u8>,
        /// Opaque cursor from a previous page's nextCursor
        #[arg(long, value_name = "CURSOR")]
        before: Option<String>,
    },
}

#[derive(Subcommand)]
enum OwnerVerb {
    /// Print one compact cross-Space operational brief
    ///
    /// Credential: Owner or Admin.
    Brief {
        /// Resume scanning older Inbox rows from a previous brief's pendingInboxDecisionsNextCursor
        #[arg(long, value_name = "CURSOR", value_parser = inbox_cursor)]
        inbox_cursor: Option<String>,
    },
}

#[derive(Subcommand)]
enum WebhookVerb {
    /// Send one `webhook.test` event to the configured webhook and report the outcome
    ///
    /// Credential: Admin.
    Test {
        /// Webhook id declared in hub.yaml
        #[arg(value_parser = webhook_id)]
        id: String,
    },
}

#[derive(Subcommand)]
enum ImportWorker {
    /// Store a complete Worker credential document
    ///
    /// Takes exactly one source, validates the document, takes the Worker Instance Lock, and
    /// writes worker/credentials.json atomically with owner-only permissions.
    ///
    /// Credential: none.
    Worker {
        /// Credential document file
        #[arg(
            long,
            value_name = "PATH",
            required_unless_present = "stdin",
            conflicts_with = "stdin"
        )]
        file: Option<String>,
        /// Read the credential document from standard input
        #[arg(long)]
        stdin: bool,
    },
}

#[derive(Subcommand)]
enum CheckTarget {
    /// Validate $MYRLET_HOME/worker/worker.yaml offline
    ///
    /// Uses the Worker startup schema and rules without reading credentials, taking the
    /// Worker lock, resolving executor binaries, or contacting the Hub.
    ///
    /// Credential: none.
    Config,
}

fn mcp_client(raw: &str) -> Option<McpConfigClient> {
    match raw {
        "claude" => Some(McpConfigClient::Claude),
        "codex" => Some(McpConfigClient::Codex),
        "cursor" => Some(McpConfigClient::Cursor),
        _ => None,
    }
}

fn direction(raw: &str) -> Option<TaskTreeDirection> {
    match raw {
        "ancestors" => Some(TaskTreeDirection::Ancestors),
        "descendants" => Some(TaskTreeDirection::Descendants),
        _ => None,
    }
}

fn inbox_cursor(raw: &str) -> Result<String, String> {
    protocol::InboxCursor::decode(raw)
        .map(|cursor| cursor.encode())
        .ok_or_else(|| "inbox cursor must be a previously returned Inbox cursor".to_owned())
}

fn completion_shell(raw: &str) -> Option<CompletionShell> {
    match raw {
        "bash" => Some(CompletionShell::Bash),
        "zsh" => Some(CompletionShell::Zsh),
        "fish" => Some(CompletionShell::Fish),
        _ => None,
    }
}

/// The complete clap command definition, used to generate shell completions.
pub fn command() -> clap::Command {
    Cli::command()
}

/// A parse failure plus whether `--json` was requested, which selects the error format.
pub struct ParseFailure {
    pub error: CliError,
    pub json: bool,
}

/// Parsed command line: the global `--json` flag plus the selected command.
pub struct ParsedCli {
    pub json: bool,
    pub command: Command,
}

/// Read and decode one JSON host file (a TaskDefinition or Schedule template).
pub(super) fn read_json_file<T: serde::de::DeserializeOwned>(path: &str) -> Result<T, CliError> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| CliError::Runtime(format!("failed to read {path}: {error}")))?;
    serde_json::from_str(&text)
        .map_err(|error| CliError::Runtime(format!("failed to decode {path}: {error}")))
}

fn usage(message: impl Into<String>) -> CliError {
    CliError::Usage(message.into())
}

/// Parse the arguments after the executable name.
///
/// `--help`/`-h` yields [`Command::Help`]. A clap failure becomes a usage error; its format
/// follows a `--json` flag clap recognized before the failure.
pub fn parse_args(args: &[String]) -> Result<ParsedCli, ParseFailure> {
    let argv = || std::iter::once("myrlet").chain(args.iter().map(String::as_str));
    match Cli::try_parse_from(argv()) {
        Ok(cli) => match cli.verb.resolve() {
            Ok(command) => Ok(ParsedCli {
                json: cli.json,
                command,
            }),
            Err(error) => Err(ParseFailure {
                error,
                json: cli.json,
            }),
        },
        Err(error) if error.kind() == clap::error::ErrorKind::DisplayVersion => Ok(ParsedCli {
            json: args.iter().any(|arg| arg == "--json"),
            command: Command::Version,
        }),
        Err(error) if !error.use_stderr() => Ok(ParsedCli {
            json: false,
            command: Command::Help(error.render().to_string()),
        }),
        Err(error) => {
            let json = Cli::command()
                .ignore_errors(true)
                .try_get_matches_from(argv())
                .ok()
                .and_then(|matches| matches.get_one::<bool>("json").copied())
                .unwrap_or(false);
            let rendered = error.render().to_string();
            let message = rendered.strip_prefix("error: ").unwrap_or(&rendered);
            Err(ParseFailure {
                error: usage(message.trim_end()),
                json,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    /// clap validates every command, argument, group, and conflict reference.
    #[test]
    fn grammar_definition_is_consistent() {
        use clap::CommandFactory;
        super::Cli::command().debug_assert();
    }
}
