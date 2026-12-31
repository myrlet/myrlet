//! The top-level clap grammar: every one-word command and its parsed arguments.

use clap::Subcommand;

use super::{resource, task, ListCommand};
pub(crate) use options::{
    ActivityArgs, BackupArgs, ClaimArgs, CompletionsArgs, DeleteArgs, DownloadArgs,
    EligibilityArgs, EnrollArgs, ExportArgs, FailArgs, FinishArgs, LoginArgs, PairArgs, PruneArgs,
    RestoreArgs, ResultArgs, RoundsArgs, SettleArgs, ShowArgs, StatsArgs, TreeArgs,
};
pub(crate) use subcommands::{
    ChatVerb, CheckTarget, DoneTask, ImportWorker, LocalTarget, LocalTask, McpVerb, OwnerVerb,
    TaskKey, WebhookVerb,
};
pub(crate) use task_control::{
    AnswerArgs, AppendArgs, AttachArgs, CancelArgs, CloseArgs, DetachArgs, LinkArgs, PauseArgs,
    RevokeArgs, UnlinkArgs, WatchArgs,
};

mod options;
mod subcommands;
mod task_control;

#[derive(Subcommand)]
pub(super) enum Verb {
    /// Run the built-in stdio MCP (Model Context Protocol) JSON-RPC 2.0 server
    ///
    /// Reads newline-delimited JSON-RPC requests on standard input and writes only MCP
    /// protocol frames to standard output; diagnostics go to standard error. Tools reuse
    /// the existing Hub URL, credential selection, and server-side authorization.
    ///
    /// Credential: the selected Worker, Readonly, Owner or Admin credential for each tool call.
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
    /// Credential: none required; the selected Worker, Readonly, Owner or Admin credential is validated read-only when present.
    Doctor,
    /// Print a shell completion script for zsh, bash, or fish
    ///
    /// Writes the generated script to stdout. Read-only and offline: never contacts the Hub
    /// or reads credentials. Does not support `--json`.
    ///
    /// Credential: none.
    Completions(CompletionsArgs),
    /// List tasks, messages, workers, spaces, prompts, roles, capabilities, credentials, schedules, webhooks, event-subscriptions, or webhook-deliveries
    #[command(subcommand, arg_required_else_help = false)]
    List(ListCommand),
    /// Show one Task, one Round, worker:<id>, message:<id>, space:<id>, prompt:<id>, role:<name>, doc:<id>, schedule:<id>, webhook:<id>, policy, or settings
    ///
    /// A prompt or document prints its Markdown, or the full record with --json.
    /// `--round <n>` prints that Round's summary, latest Progress, and Result.
    /// `space:<id> --grants` lists that Space's explicit Worker grants for global readers.
    /// `doc:<id> --revisions` lists retained prior revisions; `--revision <n>` prints one.
    ///
    /// Credential: Admin for policy, settings and webhooks; none for local worker-config. Otherwise Readonly, Owner or Admin; scoped Workers can read Tasks and Spaces but not grants.
    Show(ShowArgs),
    /// Download one confirmed Artifact, or the raw Harness stdout archive with --archive
    ///
    /// The bytes stream to a temporary file beside --output, are verified against the
    /// confirmed byte count and SHA-256, and are published without overwriting an existing
    /// destination. --json prints a compact receipt; downloaded bytes never reach stdout.
    /// With --archive, the Artifact ID is omitted and the response is fetched from
    /// GET /v1/tasks/:id/archive.
    ///
    /// Credential: Readonly, Owner, Admin or scoped Worker; the Task must be fully readable.
    Download(DownloadArgs),
    /// Write a consistent Hub backup archive (.tar.gz) of the Hub data root
    ///
    /// The Hub copies hub.sqlite through the SQLite Online Backup API from a separate
    /// read-only connection, so live writes proceed in WAL mode, then archives hub.sqlite,
    /// hub.yaml, archives/, artifacts/, and a manifest.json of sizes and SHA-256s.
    /// admin.sock and hub.lock are excluded. A relative --output resolves against the
    /// caller's cwd; the Hub service identity writes the destination, which must not exist.
    ///
    /// Credential: Hub-local Root with --local, on the Hub host as the OS administrator.
    Backup(BackupArgs),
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
    Prune(PruneArgs),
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
    Restore(RestoreArgs),
    /// Export one Space as a JSONL or Markdown retrospective summary
    ///
    /// Reads only public Hub read endpoints; the output contains Tasks, Rounds, Usage,
    /// Links, Space Chat, and the Inbox summary, and never credentials or token material.
    /// The --output extension selects JSONL (.jsonl) or Markdown (.md); --format overrides it.
    /// --since <ms> keeps Tasks updated, Rounds started, or Space Chat messages created at
    /// or after the Unix-ms timestamp.
    ///
    /// Credential: Readonly, Owner or Admin.
    Export(ExportArgs),
    /// Create a draft Task, Inbox message, space:<id>, capability:<name>, role:<name>, schedule, webhook:<id>, credential, webtoken, or password
    ///
    /// create task --title <t> saves a draft for manual release.
    /// create message --task-id <id> --message <text> [--intent notice|decision] [--choice <id>=<label>]...
    /// sends a notice (default) or an immutable decision request with up to 16 choices.
    /// create space:<id> --name <name>; create
    /// capability:<name> --description <text>; create schedule --name <n> --file <path>
    /// --next-trigger-at-ms <ms>; create credential [--local]; create webtoken --local; create
    /// password --local. A passphrase is read twice from the controlling terminal with echo disabled,
    /// never from an argument. Prompts are written with `update prompt:<id>`.
    ///
    /// Credential: Owner or Admin for task; claiming Worker for message; Owner or
    /// Admin for schedule; Admin for space, capability, Role, webhook or credential. Local Root
    /// with --local may issue credentials and is required for webtoken or password.
    Create(Box<resource::CreateArgs>),
    /// Edit a Task, message:<id> read state, worker:<id>, space:<id>, schedule:<id>, webhook:<id>, prompt:<id>, role:<name>, doc:<id>, the approval policy, or runtime settings
    ///
    /// update <task-id> edits an unclaimed Task; omitted fields stay unchanged and at least
    /// one edit is required. update role:<name> reads the current Role and preserves omitted fields
    /// with inline flags. --tag and --capability replace their respective lists. Use
    /// --clear-capabilities, --clear-preferred-worker, --clear-preferred-executor-kind or
    /// --clear-preferred-executor-name to clear routing fields. Use --file alone for full
    /// replacement, resetting omitted fields to defaults.
    /// update worker-config edits local worker.yaml offline. update worker:<id> sets --permission-tier or --name;
    /// update space:<id> sets --name, --grant-worker <id> --access read|collaborate,
    /// or --revoke-worker <id>; update prompt:<id> --file <path> creates or replaces the
    /// scope's Prompt; update doc:<id> --file <path> --expected-revision <n> replaces a
    /// coordinator Document; update schedule:<id> edits the Schedule record; update policy
    /// --auto-approve <bool>. update settings edits runtime archiveRetentionDays or Remote MCP
    /// mode/allowAdminToken/OAuth allowlists without restarting the Hub. update message:<id> sets the Admin-only shared read marker or
    /// withdraws the sending Worker's own unanswered decision request.
    ///
    /// Credential: Owner or Admin for a Task, schedule, or Document; Admin for read state, settings and
    /// other Hub configuration; the sending Worker for Inbox withdrawal; none for worker-config.
    Update(Box<resource::UpdateArgs>),
    /// Answer one Inbox decision request and forward the response to the originating Task
    ///
    /// Records one durable answer (a supported choice ID or nonblank free text) and forwards
    /// it once through the existing Task append control path. Exit 0 means the answer was
    /// recorded; inspect appendResult for the Task Append outcome, which never proves the
    /// requested work happened.
    ///
    /// Credential: Owner or Admin.
    Answer(AnswerArgs),
    /// Post messages and Task mentions or read Space Chat history
    ///
    /// chat post --space <id> [--from-task <id>] --message <text> [--intent notice|decision] [--choice <id>=<label>]...
    /// chat list --space <id> [--limit <n>] [--before <cursor>]
    ///
    /// Credential: a Task sender needs an active claim and Space collaborate authority;
    /// Owner and Admin may post standalone; any Space reader may list.
    Chat {
        #[command(subcommand)]
        command: ChatVerb,
    },
    /// Summarize Worker capacity, Tasks, decisions and mentions with owner brief
    ///
    /// `owner brief` prints one compact cross-Space operational snapshot for an Owner
    /// Agent: connected and offline Workers with slot usage, operational Tasks grouped by
    /// Space, pending unanswered Inbox decisions, recent `@owner`/`@admin` Space Chat
    /// messages, and pointers to each Space's `doc:space:<id>:memory` and
    /// `doc:space:<id>:board`.
    ///
    /// Credential: Readonly, Owner or Admin.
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
    /// Deleting a Space also removes its grants and Prompt. Deleting a Role leaves existing Tasks intact.
    ///
    /// Credential: Admin, or Owner for schedule:<id>.
    Delete(DeleteArgs),
    /// Submit a Task inline (--title/--prompt) or from a TaskDefinition (--file)
    ///
    /// Every claimed Harness-backed Task starts a fresh native Session. Role defaults override
    /// the normal priority, general Space and auto policy when those flags are omitted.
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
    Pair(PairArgs),
    /// Manually release an existing draft Task under the same Task ID
    ///
    /// The Task becomes queued when every dependency condition is satisfied, otherwise held.
    ///
    /// Credential: Owner or Admin.
    Trigger(TaskKey),
    /// Cancel a non-terminal Task instead of draining accepted work with close
    ///
    /// Credential: Owner or Admin.
    Cancel(CancelArgs),
    /// Submit a new Task with the same definition and sourceTaskId
    ///
    /// Never cancels or replaces the source.
    ///
    /// Credential: Owner or Admin.
    Retry(TaskKey),
    /// Change Task ownership metadata without moving the claim or changing permissions
    ///
    /// Credential: Owner or Admin.
    Take(TaskKey),
    /// Bounded ancestors or descendants of a Task
    ///
    /// Credential: Readonly, Owner, Admin or scoped Worker.
    Tree(TreeArgs),
    /// The Task's ordered Activity timeline
    ///
    /// Credential: Readonly, Owner, Admin or scoped Worker.
    Activity(ActivityArgs),
    /// The Task's durable Rounds, ascending
    ///
    /// Credential: Readonly, Owner, Admin or scoped Worker.
    Rounds(RoundsArgs),
    /// Whether a Task is claimable now and which prerequisites block it
    ///
    /// Credential: Readonly, Owner, Admin or scoped Worker.
    Eligibility(EligibilityArgs),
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
    Append(AppendArgs),
    /// Gracefully close a live execution, draining accepted work first
    ///
    /// Accepted means the drain request was latched, not Finish. Exits 1 unless accepted;
    /// repeat an uncertain request with the same --request-id.
    ///
    /// Credential: Owner, Admin, or Worker with collaborate on the Task's Space.
    Close(CloseArgs),
    /// Interrupt the active native turn of a live Task, preserving its Execution and Session
    ///
    /// An interrupted Task stays idle and retains its Slot without satisfying an idle dependency.
    /// Resume with `myrlet append`. With auto, the Task closes on the next ordinary Round settlement.
    ///
    /// Credential: Owner, Admin, or Worker with collaborate on the Task's Space.
    Pause(PauseArgs),
    /// Follow the Hub event stream, or wait for Tasks, the fleet, the Inbox, or attention to change
    ///
    /// Without targets or a wait condition, follow the Snapshot and event stream until
    /// --limit events. With up to 64 bare Task IDs, wait until any named Task is terminal
    /// (finished, failed, or cancelled), with --until idle until it is actionable idle, with --until settled until a
    /// new Round settles, or with --round <n> until that Round is durably settled. With no
    /// Task IDs, --until idle, --until settled, --until inbox, --until any, --until attention,
    /// or --round <n> waits on the visible fleet, Inbox, or high-signal attention signals;
    /// --space scopes --until attention Space Chat mention polling; --after supplies the Inbox
    /// cursor for inbox/any (global readers share Inbox visibility).
    /// --after-event resumes the Hub event stream from a previously observed eventSeq for the
    /// global stream and --until attention, settled, or any; optional --epoch carries the saved
    /// epochId so a restarted Hub can report resyncRequired. --until attention attaches the live
    /// high-signal event stream as an immediate wake hint and falls back to polling when it is
    /// unavailable. --json events include eventSeq and epochId. --timeout bounds the whole wait
    /// and reaching it exits 8.
    ///
    /// Credential: Task visibility for targeted waits; Readonly, Owner or Admin for global waits.
    Watch(WatchArgs),
    /// Read the Hub prompt, Spaces, Roles, and stats in one brief
    ///
    /// With --space, include its prompt, memory and board when available.
    /// Missing or forbidden Space documents are omitted. --json emits one object.
    ///
    /// Credential: Readonly, Owner or Admin.
    Brief {
        /// Include prompt:owner when configured
        #[arg(long)]
        owner: bool,
        /// Include orientation for this Space
        #[arg(long, value_name = "ID", value_parser = super::locator::canonical_space)]
        space: Option<protocol::SpaceId>,
    },
    /// Read-only Hub operations overview, or usage and latency analytics with --usage
    ///
    /// --usage reports Task terminal-state counts, total Rounds, token totals and cache hit
    /// rate, settled-Round duration percentiles, and a per-Worker breakdown. --space and
    /// --since filter the Task cohort; --since accepts a duration such as 24h or an
    /// RFC3339 timestamp.
    ///
    /// Credential: Readonly, Owner or Admin.
    Stats(StatsArgs),
    /// Print the complete claim-captured Context as Markdown
    ///
    /// --json prints the structured context object.
    ///
    /// Credential: none; requires the resident Worker control socket (no pull fallback).
    Context(LocalTask),
    /// Ask the Worker to reconcile the current Round's progress.json
    ///
    /// The Worker resolves the open Round and reads
    /// $MYRLET_HOME/worker/tasks/<task-id>/rounds/<number>/progress.json.
    ///
    /// Credential: none via Worker socket; direct pull fallback uses the Worker credential.
    Progress(LocalTask),
    /// Reconcile the Task Result copy; --check for advice, --status to compare
    ///
    /// The Task-wide result.md is appended to or replaced through the local file, then
    /// reconciled with `myrlet result`.
    ///
    /// Credential: none via Worker socket; direct pull fallback uses the Worker credential.
    Result(ResultArgs),
    /// Stage a local file as an Artifact; a relative path resolves against the cwd
    ///
    /// Credential: none via Worker socket; direct pull fallback uses the Worker credential.
    Attach(AttachArgs),
    /// Remove one pending or confirmed Artifact
    ///
    /// Credential: none via Worker socket; direct pull fallback uses the Worker credential.
    Detach(DetachArgs),
    /// Register one external HTTP(S) Link
    ///
    /// Myrlet never fetches it.
    ///
    /// Credential: none via Worker socket; direct pull fallback uses the Worker credential.
    Link(LinkArgs),
    /// Remove one Link
    ///
    /// Credential: none via Worker socket; direct pull fallback uses the Worker credential.
    Unlink(UnlinkArgs),
    /// Reconcile result.md; without --close a manual Task normally settles idle and retains its Slot
    ///
    /// With --close, the Worker first reconciles the Task Result and then latches the same
    /// graceful Close path used by `close` for this Worker's claimed execution. It drains the
    /// current Round and never force-kills an active turn; it is idempotent when the Task is
    /// already closing or terminal. Finish is still reported only when the Worker observes
    /// execution end.
    ///
    /// Credential: none; requires the resident Worker control socket (no pull fallback).
    Done(DoneTask),
    /// Claim the next eligible queued Task or one explicit Task as a pull Worker
    ///
    /// Works directly over Hub HTTP with worker/credentials.json and no local Worker daemon.
    /// Opens Round 1 immediately so progress, result, attach, link, settle, finish, and fail
    /// operate on the claimed Task. With no Task ID, claims the highest-priority eligible
    /// queued Task; prints no Task when none is eligible.
    ///
    /// Credential: Worker (worker/credentials.json bound to MYRLET_HUB_URL).
    Claim(ClaimArgs),
    /// Finish a pulled Task: settle the open Round idle and report Finish
    ///
    /// Credential: Worker (worker/credentials.json bound to MYRLET_HUB_URL).
    Finish(FinishArgs),
    /// Fail a pulled Task: terminate the open Round or Task abnormally and report Finish
    ///
    /// Credential: Worker (worker/credentials.json bound to MYRLET_HUB_URL).
    Fail(FailArgs),
    /// Settle the open Round of a pulled Task as idle (keeps the claim attached)
    ///
    /// Credential: Worker (worker/credentials.json bound to MYRLET_HUB_URL).
    Settle(SettleArgs),
    /// Validate and store a readonly, owner or admin API credential from stdin
    ///
    /// The secret is read from standard input (one line; no echo on a TTY), validated
    /// against the Hub, and persisted at $MYRLET_HOME/credentials.json (0600).
    ///
    /// Credential: the issued credential itself.
    Login(LoginArgs),
    /// Clear the local API credential (no server-side revoke)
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
    Enroll(EnrollArgs),
    /// Admit a pending worker:<id> to scheduling (repeatable without side effects)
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
    /// --all revokes every remote API credential and clears the Web login credential.
    ///
    /// Credential: Admin; Local Root with --local for credential or --all.
    Revoke(RevokeArgs),
}
