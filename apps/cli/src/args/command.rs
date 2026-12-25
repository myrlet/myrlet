//! The validated command model: one variant per operation the executor runs.

use std::collections::BTreeMap;

use protocol::{
    ApiCredentialTier, LocalAdminCommand, LocalCommand, PermissionTier, TaskRoutingUpdate,
};

use super::locator::{canonical_space, canonical_task, canonical_worker, tokens};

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
    },
    /// Send one explicit `webhook.test` event to a configured outbound webhook.
    WebhookTest {
        id: String,
    },
    Delete(DeleteCommand),
    Tasks(TasksCommand),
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

/// `answer message:<id> --choice-id <id> | --text <text>`.
pub struct AnswerCommand {
    pub id: String,
    pub request: protocol::AnswerMessageRequest,
    pub idempotency_key: Option<String>,
}

/// Space Chat post/list command.
pub enum ChatCommand {
    Post(ChatPostCommand),
    List(ChatListCommand),
}

pub struct ChatPostCommand {
    pub space_id: protocol::SpaceId,
    pub request: protocol::CreateSpaceMessageRequest,
    pub idempotency_key: Option<String>,
}

pub struct ChatListCommand {
    pub space_id: protocol::SpaceId,
    pub limit: Option<u8>,
    pub before: Option<protocol::SpaceMessageCursor>,
}

/// `create <target>`.
pub enum CreateCommand {
    Message {
        request: protocol::CreateMessageRequest,
        idempotency_key: Option<String>,
    },
    /// A draft needs only a title.
    Task {
        idempotency_key: Option<String>,
        title: String,
        prompt: Option<String>,
        space_id: Option<protocol::SpaceId>,
        priority: protocol::TaskPriority,
    },
    /// One Role blueprint read from --file or built from role flags.
    Role {
        name: String,
        request: Box<protocol::PutRoleRequest>,
    },
    /// One standalone Schedule with a Task Definition template.
    Schedule {
        idempotency_key: Option<String>,
        request: Box<protocol::CreateScheduleRequest>,
    },
    /// One dynamic SQLite outbound webhook; secrets are read from standard input.
    Webhook {
        request: Box<protocol::CreateWebhookRequest>,
        secret_stdin: bool,
        bearer_token_stdin: bool,
        header_stdin: Option<String>,
        test: bool,
    },
    /// A new per-device CLI/API credential; printed once.
    Credential {
        tier: ApiCredentialTier,
        label: Option<String>,
        local: bool,
    },
    Space {
        id: String,
        name: String,
    },
    Capability {
        name: String,
        description: String,
    },
    /// The initial Web Admin Token; always a Hub-local Root operation.
    WebToken,
    /// The initial operator-chosen Web login passphrase; always Hub-local Root, read from
    /// the controlling terminal by the executor in [`Command::web_password`].
    Password,
}

/// One Executor selected by kind or ACP alias for a local `worker-config` update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerConfigExecutor {
    pub kind: protocol::ExecutorKind,
    pub name: Option<String>,
}

/// A replacement model list for one local `worker-config` Executor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerConfigExecutorModels {
    pub executor: WorkerConfigExecutor,
    pub models: Vec<String>,
}

/// A validated local `update worker-config` mutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerConfigUpdate {
    pub slots: Option<u16>,
    pub replace_capabilities: Option<Vec<String>>,
    pub add_capabilities: Vec<String>,
    pub remove_capabilities: Vec<String>,
    pub add_executors: Vec<WorkerConfigExecutor>,
    pub remove_executors: Vec<WorkerConfigExecutor>,
    pub set_executor_models: Vec<WorkerConfigExecutorModels>,
}

/// `update <target>`.
pub enum UpdateCommand {
    Message {
        id: String,
        request: protocol::UpdateMessageRequest,
        idempotency_key: Option<String>,
    },
    Task {
        id: String,
        idempotency_key: Option<String>,
        dependencies: Option<Vec<protocol::Dependency>>,
        space_id: Option<protocol::SpaceId>,
        priority: Option<protocol::TaskPriority>,
        title: Option<String>,
        prompt: Option<String>,
        handle: Option<Option<protocol::TaskHandle>>,
        routing: Box<TaskRoutingUpdate>,
        completion_policy: Option<protocol::CompletionPolicy>,
        file: Option<String>,
    },
    Schedule {
        id: String,
        idempotency_key: Option<String>,
        request: Box<protocol::UpdateScheduleRequest>,
    },
    /// One dynamic SQLite outbound webhook; optional secret flags read from standard input.
    Webhook {
        id: String,
        request: Box<protocol::UpdateWebhookRequest>,
        secret_stdin: bool,
        bearer_token_stdin: bool,
        header_stdin: Option<String>,
    },
    Role {
        name: String,
        request: Box<protocol::PutRoleRequest>,
    },
    Worker {
        id: String,
        permission_tier: Option<PermissionTier>,
        name: Option<String>,
        draining: Option<bool>,
    },
    Space {
        id: String,
        name: String,
    },
    /// Grant or change one Worker's explicit access to a Space.
    SpaceGrant {
        id: String,
        worker_id: String,
        level: protocol::SpaceAccessLevel,
    },
    /// Revoke one Worker's explicit access to a Space.
    SpaceRevoke {
        id: String,
        worker_id: String,
    },
    Prompt {
        id: String,
        file: String,
    },
    Document {
        id: String,
        file: String,
        expected_revision: u64,
    },
    Policy {
        auto_approve: bool,
    },
    Settings {
        request: protocol::UpdateRuntimeSettingsRequest,
    },
    /// Update `$MYRLET_HOME/worker/worker.yaml` locally without Hub access.
    WorkerConfig(WorkerConfigUpdate),
}

/// `delete <target>`.
pub enum DeleteCommand {
    Space {
        id: String,
    },
    Prompt {
        id: String,
    },
    Capability {
        name: String,
    },
    Schedule {
        id: String,
        idempotency_key: Option<String>,
    },
    Role {
        name: String,
    },
    Webhook {
        id: String,
    },
    EventSubscription {
        id: String,
    },
}

/// Task management operations (`submit` … `eligibility`).
pub enum TasksCommand {
    Tree {
        id: String,
        direction: protocol::TaskTreeDirection,
        max_depth: Option<u8>,
        limit: Option<usize>,
    },
    Activity {
        id: String,
        after: Option<u64>,
        limit: Option<usize>,
    },
    /// Ascending page of durable Round summaries.
    Rounds {
        id: String,
        after: Option<u32>,
        limit: Option<u32>,
    },
    Eligibility {
        id: String,
    },
    Submit {
        file: Option<String>,
        idempotency_key: Option<String>,
        definition: Option<Box<protocol::TaskDefinition>>,
        role: Option<protocol::RoleName>,
        handle: Option<protocol::TaskHandle>,
        priority: Option<protocol::TaskPriority>,
    },
    /// Manually release an existing draft Task.
    Trigger {
        id: String,
        idempotency_key: Option<String>,
    },
    Retry {
        id: String,
        idempotency_key: Option<String>,
    },
    Import {
        file: String,
        variables: BTreeMap<String, String>,
        dry_run: bool,
        idempotency_key: Option<String>,
    },
    Cancel {
        id: String,
        idempotency_key: Option<String>,
        reason: Option<String>,
    },
    Take {
        id: String,
        idempotency_key: Option<String>,
    },
    /// Live append of one message to an idle or running Task.
    Append {
        id: String,
        request: protocol::TaskControlRequest,
        /// Correlate the accepted input with the Round it affects.
        wait: bool,
        /// Bound the `--wait` correlation in seconds.
        timeout_seconds: Option<u64>,
    },
    /// Session-preserving Interrupt of a live Task.
    Pause {
        id: String,
        request: protocol::TaskControlRequest,
    },
    /// Graceful close of a live Task.
    Close {
        id: String,
        request: protocol::TaskControlRequest,
    },
}

/// Administration and credential lifecycle commands.
pub enum AuthCommand {
    Login {
        hub_url: Option<String>,
        credential_id: Option<String>,
    },
    Logout,
    Whoami,
    Enroll {
        ttl_seconds: Option<u64>,
        suggested_worker_id: Option<String>,
        auto_approve: bool,
    },
    ApproveWorker {
        id: String,
    },
    RotateWorker {
        id: String,
    },
    RotateWebToken {
        local: bool,
    },
    /// Replace the shared Web login credential with a chosen passphrase; always local.
    RotateWebPassword,
    RevokeWorker {
        id: String,
    },
    RevokeCredential {
        credential_id: String,
        local: bool,
    },
    /// Revoke every remote Admin credential and clear the Web token; always local.
    RevokeAll,
}

impl AuthCommand {
    pub(crate) fn requires_admin(&self) -> bool {
        match self {
            Self::Login { .. }
            | Self::Logout
            | Self::Whoami
            | Self::RotateWebToken { local: true }
            | Self::RotateWebPassword
            | Self::RevokeCredential { local: true, .. }
            | Self::RevokeAll => false,
            Self::Enroll { .. }
            | Self::ApproveWorker { .. }
            | Self::RotateWorker { .. }
            | Self::RotateWebToken { local: false }
            | Self::RevokeWorker { .. }
            | Self::RevokeCredential { local: false, .. } => true,
        }
    }

    fn local_admin(&self) -> Option<LocalAdminCommand> {
        match self {
            Self::RotateWebToken { local: true } => Some(LocalAdminCommand::WebTokenRotate),
            Self::RevokeCredential {
                credential_id,
                local: true,
            } => Some(LocalAdminCommand::CredentialRevoke {
                credential_id: credential_id.clone(),
            }),
            Self::RevokeAll => Some(LocalAdminCommand::RevokeAll),
            _ => None,
        }
    }
}
