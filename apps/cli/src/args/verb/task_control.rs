//! Argument groups for live Task control and deliverable operations.

use clap::Args;

use super::super::locator::{canonical_space, task_target, tokens, Target};
use super::super::task;
use super::subcommands::TaskKey;

/// `answer message:<id>` flags.
#[derive(Args)]
pub(crate) struct AnswerArgs {
    /// message:<id>
    #[arg(value_parser = Target::parse)]
    pub(crate) target: Target,
    /// Choice ID offered by the decision request
    #[arg(
        long,
        allow_hyphen_values = true,
        help_heading = "Answer",
        conflicts_with = "text"
    )]
    pub(crate) choice_id: Option<String>,
    /// Nonblank free-text answer up to 60 KiB
    #[arg(
        long,
        allow_hyphen_values = true,
        help_heading = "Answer",
        conflicts_with = "choice_id"
    )]
    pub(crate) text: Option<String>,
    /// Key that makes a retried answer safe; generated when omitted
    #[arg(long)]
    pub(crate) idempotency_key: Option<String>,
}

/// `cancel <task-id>` flags.
#[derive(Args)]
pub(crate) struct CancelArgs {
    #[command(flatten)]
    pub(crate) key: TaskKey,
    #[arg(long, allow_hyphen_values = true)]
    pub(crate) reason: Option<String>,
}

/// `append <task-id>` flags.
#[derive(Args)]
pub(crate) struct AppendArgs {
    /// Bare Task ID
    #[arg(value_parser = Target::parse)]
    pub(crate) target: Target,
    #[arg(long, allow_hyphen_values = true)]
    pub(crate) message: String,
    /// Correlation ID (default: fresh)
    #[arg(long, value_name = "ID", value_parser = task::request_id)]
    pub(crate) request_id: Option<String>,
    /// Match the open Round while running or the last settled Round while idle.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub(crate) after_round: Option<u32>,
    /// Task only. Wait for the Round this input actually affects, correlated by request id.
    #[arg(long)]
    pub(crate) wait: bool,
    /// Task only. Whole-wait bound for --wait in seconds (default 300).
    #[arg(long, value_name = "SECONDS", requires = "wait",
              value_parser = clap::value_parser!(u64).range(1..=86_400))]
    pub(crate) timeout: Option<u64>,
}

/// `close <task-id>` flags.
#[derive(Args)]
pub(crate) struct CloseArgs {
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    /// Correlation ID (default: fresh)
    #[arg(long, value_name = "ID", value_parser = task::request_id)]
    pub(crate) request_id: Option<String>,
}

/// `pause <task-id>` flags.
#[derive(Args)]
pub(crate) struct PauseArgs {
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    /// Correlation ID (default: fresh)
    #[arg(long, value_name = "ID", value_parser = task::request_id)]
    pub(crate) request_id: Option<String>,
}

/// `watch` flags.
#[derive(Args)]
pub(crate) struct WatchArgs {
    #[arg(value_parser = task_target)]
    pub(crate) task_ids: Vec<String>,
    /// Events to print before exiting (global stream only)
    #[arg(long, value_name = "N", conflicts_with_all = ["task_ids", "until", "round", "after", "timeout"])]
    pub(crate) limit: Option<usize>,
    /// Wait for actionable Idle, a Round settlement, an Inbox message, either wake, or high-signal attention
    #[arg(long, value_name = "CONDITION",
              value_parser = tokens(&["idle", "settled", "inbox", "any", "attention"], |raw| {
                  matches!(raw, "idle" | "settled" | "inbox" | "any" | "attention").then(|| raw.to_string())
              }))]
    pub(crate) until: Option<String>,
    /// Space whose Space Chat mentions `--until attention` polls (default: all visible Spaces)
    #[arg(long, value_name = "ID", value_parser = canonical_space)]
    pub(crate) space: Option<protocol::SpaceId>,
    /// Wait for this Round to be durably settled
    #[arg(long, value_name = "N", conflicts_with = "until",
              value_parser = clap::value_parser!(u32).range(1..))]
    pub(crate) round: Option<u32>,
    /// Inbox cursor to wait after (opaque createdAtMs:messageId cursor)
    #[arg(long, value_name = "CURSOR")]
    pub(crate) after: Option<String>,
    /// Resume the Hub event stream after this eventSeq (global stream and
    /// --until attention, settled, or any)
    #[arg(long, value_name = "SEQ", value_parser = clap::value_parser!(u64))]
    pub(crate) after_event: Option<u64>,
    /// Previously observed event-stream epochId to pair with --after-event
    #[arg(long, value_name = "ID")]
    pub(crate) epoch: Option<String>,
    /// Whole-wait bound in seconds (targeted, fleet, or Inbox wait only)
    #[arg(long, value_name = "SECONDS",
              value_parser = clap::value_parser!(u64).range(1..=86_400))]
    pub(crate) timeout: Option<u64>,
}

/// `attach` flags.
#[derive(Args)]
pub(crate) struct AttachArgs {
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    pub(crate) path: String,
}

/// `detach` flags.
#[derive(Args)]
pub(crate) struct DetachArgs {
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    pub(crate) artifact_id: String,
}

/// `link` flags.
#[derive(Args)]
pub(crate) struct LinkArgs {
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    pub(crate) url: String,
    #[arg(long)]
    pub(crate) title: Option<String>,
}

/// `unlink` flags.
#[derive(Args)]
pub(crate) struct UnlinkArgs {
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    pub(crate) link_id: String,
}

/// `revoke` flags.
#[derive(Args)]
pub(crate) struct RevokeArgs {
    #[arg(value_parser = Target::parse, required_unless_present = "all", conflicts_with = "all")]
    pub(crate) target: Option<Target>,
    /// Revoke every remote Admin credential (requires --local)
    #[arg(long)]
    pub(crate) all: bool,
    /// Run as Hub-local Root over hub/admin.sock
    #[arg(long)]
    pub(crate) local: bool,
}
