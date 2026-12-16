//! The validated command model: one variant per operation the executor runs.

use protocol::{LocalAdminCommand, LocalCommand, PermissionTier, TaskRoutingUpdate};

use super::locator::tokens;

/// One validated CLI operation.
pub enum Command {
    /// Help was requested; the payload is clap's rendered help text.
    Help(String),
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
    Create(CreateCommand),
    Update(UpdateCommand),
    Delete(DeleteCommand),
    Tasks(TasksCommand),
    Inputs {
        task_id: String,
        status: Option<protocol::TaskInputStatus>,
    },
    ResolveInput {
        task_id: String,
        batch_id: String,
        resolution: protocol::TaskInputResolution,
    },
    Stats,
    Watch {
        limit: Option<usize>,
        /// Bare Task IDs to wait for; empty follows the global event stream.
        targets: Vec<String>,
        /// Actionable Idle a `manual` Task reports, instead of terminal only.
        until_idle: bool,
        /// A Round number that must be durably settled for the observed Task(s).
        round: Option<u32>,
        /// Whole-command bound in seconds for a targeted wait.
        timeout_seconds: Option<u64>,
    },
    Auth(AuthCommand),
    Local(LocalCommand),
}

impl Command {
    /// Whether this command needs an Admin credential (never a Worker fallback).
    pub(crate) fn requires_admin(&self) -> bool {
        match self {
            Self::List(ListCommand::Devices { local: false }) => true,
            Self::List(_)
            | Self::Show(_)
            | Self::Download(_)
            | Self::Stats
            | Self::Watch { .. } => false,
            Self::Create(CreateCommand::Task { .. } | CreateCommand::Message { .. }) => false,
            Self::Create(CreateCommand::Password) => false,
            Self::Create(_) => true,
            Self::Update(UpdateCommand::Task { .. }) => false,
            Self::Update(UpdateCommand::Message { request, .. }) => {
                matches!(request, protocol::UpdateMessageRequest::Read(_))
            }
            Self::Update(_) | Self::Delete(_) => true,
            Self::Tasks(_) | Self::Inputs { .. } | Self::ResolveInput { .. } => false,
            Self::Auth(command) => command.requires_admin(),
            Self::CheckConfig | Self::Pair { .. } | Self::ImportWorker { .. } => false,
            Self::Local(_) | Self::Help(_) => false,
        }
    }

    /// The Hub-local Root operation this command selects, if any.
    ///
    /// These connect only to `$MYRLET_HOME/hub/admin.sock`; the executor never builds an
    /// HTTP client for them. A passphrase command is prompted and dispatched separately
    /// through [`Command::web_password`], because the verifier must be derived first.
    pub(crate) fn local_admin(&self) -> Option<LocalAdminCommand> {
        match self {
            Self::List(ListCommand::Devices { local: true }) => {
                Some(LocalAdminCommand::DevicesList)
            }
            Self::Create(CreateCommand::WebToken) => Some(LocalAdminCommand::WebTokenCreate),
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
            &["draft", "held", "queued", "starting", "running", "idle", "closing", "finished", "cancelled"],
            protocol::TaskStatus::parse,
        ))]
        status: Option<protocol::TaskStatus>,
        #[arg(long, value_name = "ID")]
        parent_task_id: Option<protocol::TaskId>,
        #[arg(long = "space", value_name = "ID")]
        space_id: Option<protocol::SpaceId>,
        #[arg(long, value_name = "WORKER_ID")]
        claimed_worker_id: Option<protocol::WorkerId>,
        #[arg(long, value_name = "WORKER_ID")]
        owner_worker_id: Option<protocol::WorkerId>,
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Shared operator Inbox or your own visible messages
    ///
    /// Credential: Worker or Owner for sent messages, Admin for all messages.
    Messages {
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u8).range(1..=50))]
        limit: Option<u8>,
        #[arg(long)]
        cursor: Option<String>,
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
    /// The Hub's Admin-managed capability list
    ///
    /// Credential: any authenticated tier.
    Capabilities,
    /// Pending Device Authorization requests and issued Admin CLI credentials
    ///
    /// Credential: Admin, or Local Root with --local.
    Devices {
        /// Run as Hub-local Root over hub/admin.sock
        #[arg(long)]
        local: bool,
    },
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
    Policy,
}

/// `download <task-id> <artifact-id> --output <path>`.
pub struct DownloadCommand {
    pub task_id: String,
    pub artifact_id: String,
    pub output: String,
}

/// `create <target>`.
pub enum CreateCommand {
    Message {
        request: protocol::CreateMessageRequest,
        idempotency_key: Option<String>,
    },
    /// An unscheduled draft needs only a title.
    Task {
        idempotency_key: Option<String>,
        title: String,
        prompt: Option<String>,
        space_id: Option<protocol::SpaceId>,
        repeat: bool,
        trigger_at_ms: Option<i64>,
        repeat_every_seconds: Option<i64>,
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
        title: Option<String>,
        prompt: Option<String>,
        routing: Box<TaskRoutingUpdate>,
        completion_policy: Option<protocol::CompletionPolicy>,
        trigger_at_ms: Option<Option<i64>>,
        repeat_every_seconds: Option<Option<i64>>,
        repeat: Option<bool>,
        file: Option<String>,
    },
    Worker {
        id: String,
        permission_tier: Option<PermissionTier>,
        name: Option<String>,
        roles: Option<Vec<String>>,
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
    Policy {
        auto_approve: bool,
    },
}

/// `delete <target>`.
pub enum DeleteCommand {
    Space { id: String },
    Prompt { id: String },
    Capability { name: String },
}

/// Task coordination operations (`submit` … `eligibility`).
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
    /// Graceful close of a live Task.
    Close {
        id: String,
        request: protocol::TaskControlRequest,
    },
}

/// Administration and credential lifecycle commands.
pub enum AuthCommand {
    Login,
    Logout,
    Whoami,
    Enroll {
        ttl_seconds: Option<u64>,
        suggested_worker_id: Option<String>,
    },
    ApproveWorker {
        id: String,
    },
    ApproveDevice {
        request_id: String,
        local: bool,
    },
    DenyDevice {
        request_id: String,
        local: bool,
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
            Self::Login
            | Self::Logout
            | Self::Whoami
            | Self::ApproveDevice { local: true, .. }
            | Self::DenyDevice { local: true, .. }
            | Self::RotateWebToken { local: true }
            | Self::RotateWebPassword
            | Self::RevokeCredential { local: true, .. }
            | Self::RevokeAll => false,
            Self::Enroll { .. }
            | Self::ApproveWorker { .. }
            | Self::ApproveDevice { local: false, .. }
            | Self::DenyDevice { local: false, .. }
            | Self::RotateWorker { .. }
            | Self::RotateWebToken { local: false }
            | Self::RevokeWorker { .. }
            | Self::RevokeCredential { local: false, .. } => true,
        }
    }

    fn local_admin(&self) -> Option<LocalAdminCommand> {
        match self {
            Self::ApproveDevice {
                request_id,
                local: true,
            } => Some(LocalAdminCommand::DeviceRequestApprove {
                request_id: request_id.clone(),
            }),
            Self::DenyDevice {
                request_id,
                local: true,
            } => Some(LocalAdminCommand::DeviceRequestDeny {
                request_id: request_id.clone(),
            }),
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
