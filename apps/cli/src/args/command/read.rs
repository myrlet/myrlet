//! Read-only command models: list, show, download, and export.

use super::super::locator::{canonical_space, canonical_task, canonical_worker, tokens};

/// `list <kind>`: a plural kind with its kind-specific filters.
#[derive(clap::Subcommand)]
pub enum ListCommand {
    /// Task summaries, newest-first (Workers see only readable Spaces)
    ///
    /// Filters combine with AND; --cursor continues from a prior page's nextCursor.
    ///
    /// Credential: Worker, Owner, or Admin.
    Tasks {
        #[arg(long, value_name = "N")]
        limit: Option<usize>,
        #[arg(long, value_parser = tokens(
            &["draft", "held", "queued", "starting", "running", "idle", "closing", "finished", "failed", "cancelled"],
            protocol::TaskStatus::parse,
        ))]
        status: Option<protocol::TaskStatus>,
        #[arg(long, value_name = "ID", value_parser = canonical_task)]
        parent_task_id: Option<protocol::TaskId>,
        #[arg(long = "space", value_name = "ID", value_parser = canonical_space)]
        space_id: Option<protocol::SpaceId>,
        #[arg(long, value_name = "WORKER_ID", value_parser = canonical_worker)]
        claimed_worker_id: Option<protocol::WorkerId>,
        #[arg(long, value_name = "WORKER_ID", value_parser = canonical_worker)]
        owner_worker_id: Option<protocol::WorkerId>,
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Shared operator Inbox messages or per-Task pending/unread summary, newest first
    ///
    /// With --summary, returns bounded per-Task pending decision and unread notice counts
    /// aggregated across all Inbox pages instead of message bodies.
    ///
    /// Credential: Owner or Admin.
    Messages {
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u8).range(1..=100))]
        limit: Option<u8>,
        #[arg(long)]
        cursor: Option<String>,
        /// Return the bounded per-Task Inbox summary projection
        #[arg(long)]
        summary: bool,
    },
    /// Enrolled Workers, tier, approval, and scheduling inventory
    ///
    /// Credential: Owner or Admin.
    Workers,
    /// The Space catalog (Workers see only Spaces they may read)
    ///
    /// Credential: Worker, Owner, or Admin.
    Spaces,
    /// Configured scoped Prompts
    ///
    /// Credential: Owner or Admin.
    Prompts,
    /// Static Role (Task Blueprint) definitions
    ///
    /// Credential: Owner or Admin.
    Roles,
    /// The Hub's Admin-managed capability list
    ///
    /// Credential: any authenticated tier.
    Capabilities,
    /// Issued Admin CLI credentials
    ///
    /// Credential: Admin, or Local Root with --local.
    Credentials {
        /// Run as Hub-local Root over hub/admin.sock
        #[arg(long)]
        local: bool,
    },
    /// Standalone Schedules
    ///
    /// Credential: Owner or Admin.
    Schedules,
    /// Recent outbound webhook delivery receipts, newest first (at most 50)
    ///
    /// Credential: Admin.
    WebhookDeliveries,
    /// Outbound webhooks merged from hub.yaml and SQLite, with secrets redacted
    ///
    /// Credential: Admin.
    Webhooks,
    /// Dynamic Remote MCP Events subscriptions, sanitized
    ///
    /// Credential: Admin.
    EventSubscriptions,
}

/// `show <target>`.
pub enum ShowCommand {
    Message {
        id: String,
    },
    Task {
        id: String,
    },
    /// One Round of a Task, with its latest Progress and Result.
    Round {
        id: String,
        number: u32,
    },
    Worker {
        id: String,
    },
    Space {
        id: String,
    },
    /// Inspect a Space's explicit Worker grants.
    SpaceGrants {
        id: String,
    },
    Prompt {
        id: String,
    },
    Document {
        id: String,
        revisions: bool,
        revision: Option<u64>,
    },
    Role {
        name: String,
    },
    Schedule {
        id: String,
    },
    Webhook {
        id: String,
    },
    Policy,
    Settings,
    /// Show the local `$MYRLET_HOME/worker/worker.yaml` configuration.
    WorkerConfig,
}

/// Which Task content `download` retrieves.
pub enum DownloadTarget {
    /// One confirmed Artifact by ID.
    Artifact(String),
    /// The exact uncompressed Harness stdout archive.
    Archive,
}

/// `download <task-id> <artifact-id> --output <path>` or
/// `download <task-id> --archive --output <path>`.
pub struct DownloadCommand {
    pub task_id: String,
    pub target: DownloadTarget,
    pub output: String,
}

/// The output format of `myrlet export`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Jsonl,
    Markdown,
}

impl ExportFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Jsonl => "jsonl",
            Self::Markdown => "markdown",
        }
    }
}

/// `export --space <id> [--since <ms>] --output <path>`.
pub struct ExportCommand {
    pub space_id: protocol::SpaceId,
    pub since_ms: Option<i64>,
    pub output: String,
    pub format: ExportFormat,
}
