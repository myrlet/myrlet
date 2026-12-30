//! The validated command model: one variant per operation the executor runs.

use protocol::{LocalAdminCommand, LocalCommand};

mod auth;
mod create;
mod delete;
mod messaging;
mod read;
mod tasks;
mod update;

pub use auth::AuthCommand;
pub use create::CreateCommand;
pub use delete::DeleteCommand;
pub use messaging::{AnswerCommand, ChatCommand, ChatListCommand, ChatPostCommand};
pub use read::{
    DownloadCommand, DownloadTarget, ExportCommand, ExportFormat, ListCommand, ShowCommand,
};
pub use tasks::TasksCommand;
pub use update::{
    RoleUpdate, UpdateCommand, WorkerConfigExecutor, WorkerConfigExecutorModels, WorkerConfigUpdate,
};

/// Shells supported by `myrlet completions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionShell {
    Bash,
    Zsh,
    Fish,
}

/// Target MCP client for the offline `myrlet mcp config` snippet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpConfigClient {
    Claude,
    Codex,
    Cursor,
}

/// One validated CLI operation.
pub enum Command {
    /// Help was requested; the payload is clap's rendered help text.
    Help(String),
    /// Report the package version and embedded Git revision.
    Version,
    /// Run read-only local and Hub diagnostics.
    Doctor,
    /// Write one shell completion script to stdout.
    Completions(CompletionShell),
    /// Serve the built-in stdio MCP JSON-RPC 2.0 server.
    Mcp,
    /// Print a ready-to-paste stdio MCP client configuration snippet.
    McpConfig {
        client: McpConfigClient,
    },
    /// Claim the next eligible or an explicit Task as a direct-HTTP pull Worker.
    Claim {
        task_id: Option<protocol::TaskId>,
        slot_id: Option<protocol::SlotId>,
        capabilities: Vec<String>,
        executor_kind: Option<protocol::ExecutorKind>,
    },
    /// Settle the open Round idle and finish a pulled Task.
    Finish {
        task_id: protocol::TaskId,
    },
    /// Terminate and fail a pulled Task.
    Fail {
        task_id: protocol::TaskId,
        diagnostic: Option<String>,
    },
    /// Settle the open Round of a pulled Task idle.
    Settle {
        task_id: protocol::TaskId,
        idle: bool,
    },
    /// Validate `$MYRLET_HOME/worker/worker.yaml` without credentials or network access.
    CheckConfig,
    /// Redeem an enrollment code from standard input and persist the Worker credential.
    Pair {
        hub_url: Option<String>,
        worker_id: Option<String>,
    },
    /// Import a complete Worker credential document from a file or standard input.
    ImportWorker {
        file: Option<String>,
        stdin: bool,
    },
    List(ListCommand),
    Show(ShowCommand),
    Download(DownloadCommand),
    /// Write one Hub-local Root backup archive of the Hub data root.
    Backup {
        output: String,
    },
    /// Prune old terminal Task archives and expired idempotency keys, then reclaim SQLite space.
    Prune {
        older_than_ms: i64,
        dry_run: bool,
    },
    /// Restore one Hub backup archive into a stopped Hub directory.
    Restore {
        input: String,
        target: String,
        force: bool,
    },
    /// Read-only export of one Space as JSONL or Markdown.
    Export(ExportCommand),
    Create(CreateCommand),
    Update(UpdateCommand),
    Answer(AnswerCommand),
    Chat(ChatCommand),
    /// Print one compact cross-Space operational brief for Owner Agents.
    OwnerBrief {
        /// Opaque Inbox cursor to continue scanning older Inbox decisions.
        inbox_cursor: Option<String>,
        /// Opaque cursor to continue scanning older Space Chat owner mentions.
        mentions_cursor: Option<String>,
    },
    /// Send one explicit `webhook.test` event to a configured outbound webhook.
    WebhookTest {
        id: String,
    },
    Delete(DeleteCommand),
    Tasks(TasksCommand),
    Brief {
        owner: bool,
        space_id: Option<protocol::SpaceId>,
    },
    Stats {
        usage: bool,
        space_id: Option<protocol::SpaceId>,
        since: Option<String>,
    },
    Watch {
        limit: Option<usize>,
        /// Bare Task IDs to wait for; empty follows the global event stream unless a wait
        /// condition selects the fleet wait.
        targets: Vec<String>,
        /// Actionable Idle a `manual` Task reports, instead of terminal only.
        until_idle: bool,
        /// Any Round settlement observed after the wait begins.
        until_settled: bool,
        /// Wait for a new Inbox message.
        until_inbox: bool,
        /// Wait for a fleet Round settlement or a new Inbox message.
        until_any: bool,
        /// Wait for high-signal Owner attention signals only.
        until_attention: bool,
        /// Space whose Space Chat mentions attention polling tracks; absent polls all Spaces.
        space: Option<protocol::SpaceId>,
        /// Inbox cursor to wait after; absent establishes the wait's own baseline.
        inbox_after: Option<protocol::InboxCursor>,
        /// Resume the event stream after this previously observed eventSeq.
        after_event: Option<u64>,
        /// Previously observed event-stream epochId paired with `after_event`.
        epoch: Option<String>,
        /// A Round number that must be durably settled for the observed Task(s).
        round: Option<u32>,
        /// Whole-command bound in seconds for a targeted or fleet wait.
        timeout_seconds: Option<u64>,
    },
    Auth(AuthCommand),
    Local(LocalCommand),
}

impl Command {
    /// Whether this command needs an Admin credential (never a Worker fallback).
    pub(crate) fn requires_admin(&self) -> bool {
        match self {
            Self::List(ListCommand::Credentials { local: false })
            | Self::List(ListCommand::Webhooks)
            | Self::List(ListCommand::EventSubscriptions)
            | Self::List(ListCommand::WebhookDeliveries)
            | Self::Show(ShowCommand::Webhook { .. })
            | Self::WebhookTest { .. } => true,
            Self::Show(ShowCommand::Settings) => true,
            Self::Mcp
            | Self::McpConfig { .. }
            | Self::List(_)
            | Self::Show(_)
            | Self::Download(_)
            | Self::Brief { .. }
            | Self::Stats { .. }
            | Self::Watch { .. }
            | Self::Doctor
            | Self::Completions(_)
            | Self::Backup { .. }
            | Self::Prune { .. }
            | Self::Restore { .. }
            | Self::Export(_) => false,
            Self::Create(
                CreateCommand::Task { .. }
                | CreateCommand::Message { .. }
                | CreateCommand::Schedule { .. },
            ) => false,
            Self::Create(CreateCommand::Password) => false,
            Self::Create(CreateCommand::Credential { local, .. }) => !local,
            Self::Create(_) => true,
            Self::Update(
                UpdateCommand::Task { .. }
                | UpdateCommand::Schedule { .. }
                | UpdateCommand::Document { .. }
                | UpdateCommand::WorkerConfig(_),
            ) => false,
            Self::Update(UpdateCommand::Message { request, .. }) => {
                matches!(request, protocol::UpdateMessageRequest::Read(_))
            }
            Self::Answer(_) => false,
            Self::Chat(_) => false,
            Self::OwnerBrief { .. } => false,
            Self::Delete(DeleteCommand::Schedule { .. }) => false,
            Self::Update(_) | Self::Delete(_) => true,
            Self::Tasks(_) => false,
            Self::Auth(command) => command.requires_admin(),
            Self::CheckConfig
            | Self::Pair { .. }
            | Self::ImportWorker { .. }
            | Self::Claim { .. }
            | Self::Finish { .. }
            | Self::Fail { .. }
            | Self::Settle { .. } => false,
            Self::Local(_) | Self::Help(_) | Self::Version => false,
        }
    }

    /// Whether this command requires an explicit `MYRLET_HOME` with no default fallback.
    pub(crate) fn requires_explicit_home(&self) -> bool {
        matches!(
            self,
            Self::CheckConfig
                | Self::Pair { .. }
                | Self::ImportWorker { .. }
                | Self::Show(ShowCommand::WorkerConfig)
                | Self::Update(UpdateCommand::WorkerConfig(_))
                | Self::Backup { .. }
                | Self::Prune { .. }
                | Self::Restore { .. }
        ) || self.local_admin().is_some()
            || self.web_password().is_some()
    }

    /// The Hub-local Root operation this command selects, if any.
    ///
    /// These connect only to `$MYRLET_HOME/hub/admin.sock`; the executor never builds an
    /// HTTP client for them. A passphrase command is prompted and dispatched separately
    /// through [`Command::web_password`], because the verifier must be derived first.
    pub(crate) fn local_admin(&self) -> Option<LocalAdminCommand> {
        match self {
            Self::List(ListCommand::Credentials { local: true }) => {
                Some(LocalAdminCommand::CredentialsList)
            }
            Self::Create(CreateCommand::WebToken) => Some(LocalAdminCommand::WebTokenCreate),
            Self::Create(CreateCommand::Credential {
                tier,
                label,
                local: true,
            }) => Some(LocalAdminCommand::CredentialIssue {
                tier: *tier,
                label: label.clone(),
            }),
            Self::Backup { output } => Some(LocalAdminCommand::Backup {
                output: output.clone(),
            }),
            Self::Prune {
                older_than_ms,
                dry_run,
            } => Some(LocalAdminCommand::Prune {
                older_than_ms: *older_than_ms,
                dry_run: *dry_run,
            }),
            Self::Auth(command) => command.local_admin(),
            _ => None,
        }
    }

    /// Whether this command prompts for a Web login passphrase, and whether it creates the
    /// initial credential (`true`) or rotates an existing one (`false`).
    pub(crate) fn web_password(&self) -> Option<bool> {
        match self {
            Self::Create(CreateCommand::Password) => Some(true),
            Self::Auth(AuthCommand::RotateWebPassword) => Some(false),
            _ => None,
        }
    }
}
