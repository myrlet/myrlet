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
    /// Explain why the Task is being cancelled
    #[arg(long, allow_hyphen_values = true)]
    pub(crate) reason: Option<String>,
}

/// `append <task-id>` flags.
#[derive(Args)]
pub(crate) struct AppendArgs {
    /// Bare Task ID
    #[arg(value_parser = Target::parse)]
    pub(crate) target: Target,
    /// Input to steer a running Task or start its next Round from idle
    #[arg(long, allow_hyphen_values = true)]
    pub(crate) message: String,
    /// Reuse this ID for an uncertain retry; generated when omitted
    #[arg(long, value_name = "ID", value_parser = task::request_id)]
    pub(crate) request_id: Option<String>,
    /// Match the open Round while running or the last settled Round while idle.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub(crate) after_round: Option<u32>,
    /// Wait for the affected Round to settle, not for Task Finish
    #[arg(long)]
    pub(crate) wait: bool,
    /// Bound --wait in seconds (default 300; exit 8 on timeout)
    #[arg(long, value_name = "SECONDS", requires = "wait",
              value_parser = clap::value_parser!(u64).range(1..=86_400))]
    pub(crate) timeout: Option<u64>,
}

/// `close <task-id>` flags.
#[derive(Args)]
pub(crate) struct CloseArgs {
    /// Live Task to drain and close
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    /// Reuse this ID for an uncertain retry; generated when omitted
    #[arg(long, value_name = "ID", value_parser = task::request_id)]
    pub(crate) request_id: Option<String>,
}

/// `pause <task-id>` flags.
#[derive(Args)]
pub(crate) struct PauseArgs {
    /// Live Task to interrupt without ending its Session
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    /// Reuse this ID for an uncertain retry; generated when omitted
    #[arg(long, value_name = "ID", value_parser = task::request_id)]
    pub(crate) request_id: Option<String>,
}

/// `watch` flags.
#[derive(Args)]
pub(crate) struct WatchArgs {
    /// Wait for any of up to 64 Tasks; omit for the global stream or fleet wait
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
    /// Task to receive this Artifact
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    /// Regular file to stage; relative paths start in the current directory
    pub(crate) path: String,
}

/// `detach` flags.
#[derive(Args)]
pub(crate) struct DetachArgs {
    /// Task that owns the Artifact
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    /// Pending or confirmed Artifact ID to remove
    pub(crate) artifact_id: String,
}

/// `link` flags.
#[derive(Args)]
pub(crate) struct LinkArgs {
    /// Task to receive this Link
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    /// External HTTP(S) URL to register without fetching
    pub(crate) url: String,
    /// Display label for the Link
    #[arg(long)]
    pub(crate) title: Option<String>,
}

/// `unlink` flags.
#[derive(Args)]
pub(crate) struct UnlinkArgs {
    /// Task that owns the Link
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    /// Registered Link ID to remove
    pub(crate) link_id: String,
}

/// `revoke` flags.
#[derive(Args)]
pub(crate) struct RevokeArgs {
    /// worker:<id> or credential:<id>; omit for --all --local
    #[arg(value_parser = Target::parse, required_unless_present = "all", conflicts_with = "all")]
    pub(crate) target: Option<Target>,
    /// Revoke every remote API credential and clear the Web login credential (requires --local)
    #[arg(long)]
    pub(crate) all: bool,
    /// Hub-local Root for credential:<id> or --all only; not valid for Workers
    #[arg(long)]
    pub(crate) local: bool,
}
