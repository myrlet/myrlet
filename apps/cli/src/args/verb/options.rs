//! Argument groups for observe, export, admin, and artifact commands.

use clap::Args;
use protocol::TaskTreeDirection;

use super::super::command::CompletionShell;
use super::super::locator::{canonical_space, task_target, tokens, worker_id, Target};

/// `completions`: target shell.
#[derive(Args)]
pub(crate) struct CompletionsArgs {
    /// Target shell
    #[arg(value_parser = tokens(&["zsh", "bash", "fish"], completion_shell))]
    pub(crate) shell: CompletionShell,
}

/// `show <target>` flags.
#[derive(Args)]
pub(crate) struct ShowArgs {
    /// <task-id>, worker:<id>, message:<id>, space:<id>, prompt:<id>, role:<name>, doc:<id>, schedule:<id>, webhook:<id>, worker-config, policy, or settings
    #[arg(value_parser = Target::parse)]
    pub(crate) target: Target,
    /// With a Task target, show this Round number
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub(crate) round: Option<u32>,
    /// With a space:<id> target, list explicit Worker grants
    #[arg(long)]
    pub(crate) grants: bool,
    /// With a doc:<id> target, list retained prior revisions, newest first
    #[arg(long, conflicts_with = "revision")]
    pub(crate) revisions: bool,
    /// With a doc:<id> target, show one retained prior revision
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..), conflicts_with = "revisions")]
    pub(crate) revision: Option<u64>,
}

/// `download` flags.
#[derive(Args)]
pub(crate) struct DownloadArgs {
    /// Task that owns the download
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    /// Confirmed Artifact ID; required unless --archive is given
    #[arg(required_unless_present = "archive", conflicts_with = "archive")]
    pub(crate) artifact_id: Option<String>,
    /// Download the raw Harness stdout archive instead of an Artifact
    #[arg(long, conflicts_with = "artifact_id")]
    pub(crate) archive: bool,
    /// Destination path; an existing file is never overwritten
    #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
    pub(crate) output: String,
}

/// `backup` flags.
#[derive(Args)]
pub(crate) struct BackupArgs {
    /// Destination tar.gz path; an existing file is never overwritten
    #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
    pub(crate) output: String,
    /// Run as Hub-local Root over hub/admin.sock
    #[arg(long)]
    pub(crate) local: bool,
}

/// `prune` flags.
#[derive(Args)]
pub(crate) struct PruneArgs {
    /// Prune archives only for terminal Tasks whose terminal time is older than this duration (for example 30d, 24h, 30m)
    #[arg(long, value_name = "DURATION", value_parser = clap::builder::NonEmptyStringValueParser::new())]
    pub(crate) older_than: String,
    /// Report eligible archive files, idempotency keys, and bytes without changing anything
    #[arg(long)]
    pub(crate) dry_run: bool,
    /// Run as Hub-local Root over hub/admin.sock
    #[arg(long)]
    pub(crate) local: bool,
}

/// `restore` flags.
#[derive(Args)]
pub(crate) struct RestoreArgs {
    /// Backup archive (.tar.gz) to restore
    #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
    pub(crate) input: String,
    /// Destination Hub directory (for example $MYRLET_HOME/hub)
    #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
    pub(crate) target: String,
    /// Replace a non-empty target directory after checking hub.lock is not held
    #[arg(long)]
    pub(crate) force: bool,
    /// Run as offline Hub-local Root
    #[arg(long)]
    pub(crate) local: bool,
}

/// `export` flags.
#[derive(Args)]
pub(crate) struct ExportArgs {
    /// Space to export
    #[arg(long, value_name = "ID", value_parser = canonical_space)]
    pub(crate) space: protocol::SpaceId,
    /// Unix-ms lower bound on Task/Round/Space-Chat timestamps
    #[arg(long, value_name = "MS")]
    pub(crate) since: Option<i64>,
    /// Destination file; an existing file is never overwritten
    #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
    pub(crate) output: String,
    /// Override the output extension with jsonl or markdown
    #[arg(long, value_name = "FORMAT", value_parser = tokens(&["jsonl", "markdown"], |raw| matches!(raw, "jsonl" | "markdown").then(|| raw.to_string())))]
    pub(crate) format: Option<String>,
}

/// `delete <target>` flags.
#[derive(Args)]
pub(crate) struct DeleteArgs {
    /// space:<id>, prompt:<id>, role:<name>, capability:<name>, schedule:<id>, webhook:<id>, or event-subscription:<id>
    #[arg(value_parser = Target::parse)]
    pub(crate) target: Target,
    /// Key that makes a retried Schedule deletion safe; generated when omitted
    #[arg(long)]
    pub(crate) idempotency_key: Option<String>,
}

/// `pair` flags.
#[derive(Args)]
pub(crate) struct PairArgs {
    /// Override the Hub URL from worker.yaml
    #[arg(long, value_name = "URL")]
    pub(crate) hub_url: Option<String>,
    /// Worker ID to register instead of the suggested ID
    #[arg(long, value_name = "WORKER_ID", value_parser = worker_id)]
    pub(crate) worker_id: Option<String>,
}

/// `tree <task-id>` flags.
#[derive(Args)]
pub(crate) struct TreeArgs {
    /// Root Task for the relationship tree
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    /// Follow parents (ancestors) or children (descendants)
    #[arg(long, default_value = "descendants", value_parser = tokens(&["ancestors", "descendants"], direction))]
    pub(crate) direction: TaskTreeDirection,
    /// Maximum relationship hops from the root Task
    #[arg(long, value_name = "N")]
    pub(crate) max_depth: Option<u8>,
    /// Maximum number of related Tasks
    #[arg(long, value_name = "N")]
    pub(crate) limit: Option<usize>,
}

/// `activity <task-id>` flags.
#[derive(Args)]
pub(crate) struct ActivityArgs {
    /// Task whose Activity spans all Rounds
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    /// Only Activity after this Task-global sequence number
    #[arg(long, value_name = "SEQ")]
    pub(crate) after: Option<u64>,
    /// Maximum Activity items to return
    #[arg(long, value_name = "N")]
    pub(crate) limit: Option<usize>,
}

/// `rounds <task-id>` flags.
#[derive(Args)]
pub(crate) struct RoundsArgs {
    /// Task whose Rounds to page through
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    /// Resume after this Round number
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub(crate) after: Option<u32>,
    /// Page size (default 20, maximum 100)
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..=100))]
    pub(crate) limit: Option<u32>,
}

/// `eligibility <task-id>` flags.
#[derive(Args)]
pub(crate) struct EligibilityArgs {
    /// Task to check for claim blockers
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
}

/// `stats` flags.
#[derive(Args)]
pub(crate) struct StatsArgs {
    /// Report usage and latency analytics
    #[arg(long)]
    pub(crate) usage: bool,
    /// Restrict analytics to one Space
    #[arg(long, value_name = "ID", value_parser = canonical_space, requires = "usage")]
    pub(crate) space: Option<protocol::SpaceId>,
    /// Lower bound on Task creation time: a positive duration (for example 24h) or an RFC3339 timestamp
    #[arg(long, value_name = "WHEN", requires = "usage")]
    pub(crate) since: Option<String>,
}

/// `result <task-id>` flags.
#[derive(Args)]
pub(crate) struct ResultArgs {
    /// Local Task whose result.md to reconcile
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    /// Advisory feedback on result.md; never blocks
    #[arg(long, conflicts_with = "status")]
    pub(crate) check: bool,
    /// Compare local and Hub copies without writing
    #[arg(long)]
    pub(crate) status: bool,
}

/// `claim` flags.
#[derive(Args)]
pub(crate) struct ClaimArgs {
    /// Explicit Task ID; omitted claims the next eligible queued Task
    #[arg(value_parser = task_target)]
    pub(crate) task_id: Option<String>,
    /// Local Slot ID (`slot-1` … `slot-256`, default `slot-1`)
    #[arg(long, value_name = "SLOT")]
    pub(crate) slot: Option<String>,
    /// Capability provided by this pull Worker (repeatable)
    #[arg(long = "capability", value_name = "NAME")]
    pub(crate) capability: Vec<String>,
    /// Executor offered for the claim (default claude; also codex, pi, acp, process)
    #[arg(long, value_name = "KIND",
              value_parser = tokens(&["claude", "codex", "pi", "acp", "process"], protocol::ExecutorKind::parse))]
    pub(crate) executor: Option<protocol::ExecutorKind>,
}

/// `finish <task-id>` flags.
#[derive(Args)]
pub(crate) struct FinishArgs {
    /// Pulled Task to finish and release
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
}

/// `fail <task-id>` flags.
#[derive(Args)]
pub(crate) struct FailArgs {
    /// Pulled Task to terminate as failed
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    /// Bounded failure diagnostic recorded on a zero-Round termination
    #[arg(long, value_name = "TEXT")]
    pub(crate) diagnostic: Option<String>,
}

/// `settle <task-id>` flags.
#[derive(Args)]
pub(crate) struct SettleArgs {
    /// Pulled Task whose open Round to settle
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    /// Required: settle idle without releasing the claim
    #[arg(long)]
    pub(crate) idle: bool,
}

/// `login` flags.
#[derive(Args)]
pub(crate) struct LoginArgs {
    /// Hub URL to validate and bind the credential to (overrides MYRLET_HUB_URL)
    #[arg(long, value_name = "URL")]
    pub(crate) hub_url: Option<String>,
    /// API credential ID reported when the credential was issued (optional;
    /// derived from the Hub or a self-identifying token when omitted)
    #[arg(long, value_name = "ID")]
    pub(crate) credential_id: Option<String>,
}

/// `enroll` flags.
#[derive(Args)]
pub(crate) struct EnrollArgs {
    /// Lifetime of the one-time pairing code in seconds
    #[arg(long, value_name = "N")]
    pub(crate) ttl_seconds: Option<u64>,
    /// Default Worker ID when pair omits --worker-id
    #[arg(long, value_name = "WORKER_ID", value_parser = worker_id)]
    pub(crate) suggested_worker_id: Option<String>,
    /// Approve the newly paired Worker immediately for this single code
    #[arg(long)]
    pub(crate) auto_approve: bool,
}

fn completion_shell(raw: &str) -> Option<CompletionShell> {
    match raw {
        "bash" => Some(CompletionShell::Bash),
        "zsh" => Some(CompletionShell::Zsh),
        "fish" => Some(CompletionShell::Fish),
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
