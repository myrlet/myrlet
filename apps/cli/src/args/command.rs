//! The flat command model: one variant per one-word command and its validated options.

use protocol::{LocalAdminCommand, LocalCommand, PermissionTier};

use super::TaskRoutingUpdate;

/// One flat CLI command with its validated options.
pub enum Command {
    /// Help was requested; the payload names the command whose usage to print, if any.
    Help(Option<&'static str>),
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
    Stats,
    Watch {
        cursor: Option<u64>,
        limit: Option<usize>,
        /// Bare Task IDs to wait for; empty follows the global event stream.
        targets: Vec<String>,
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
            Self::Create(CreateCommand::Task { .. }) => false,
            Self::Create(CreateCommand::Password) => false,
            Self::Create(_) => true,
            Self::Update(UpdateCommand::Task { .. }) => false,
            Self::Update(_) | Self::Delete(_) => true,
            Self::Tasks(_) => false,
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
pub enum ListCommand {
    Tasks {
        limit: Option<usize>,
        status: Option<protocol::TaskStatus>,
        parent_task_id: Option<protocol::TaskId>,
        space_id: Option<protocol::SpaceId>,
        claimed_worker_id: Option<protocol::WorkerId>,
        owner_worker_id: Option<protocol::WorkerId>,
        cursor: Option<String>,
    },
    Workers,
    Spaces,
    Prompts,
    Capabilities,
    Devices {
        local: bool,
    },
}

/// `show <target>`.
pub enum ShowCommand {
    Task { id: String },
    Worker { id: String },
    Space { id: String },
    Prompt { id: String },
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
    /// A draft Task: a title suffices and no execution is authorized.
    Task {
        idempotency_key: Option<String>,
        title: String,
        prompt: Option<String>,
        space_id: Option<protocol::SpaceId>,
        repeat: bool,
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
    Task {
        id: String,
        idempotency_key: Option<String>,
        dependencies: Option<Vec<String>>,
        space_id: Option<protocol::SpaceId>,
        title: Option<String>,
        prompt: Option<String>,
        routing: TaskRoutingUpdate,
        completion_policy: Option<protocol::CompletionPolicy>,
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
    Finish {
        id: String,
        idempotency_key: Option<String>,
    },
    Take {
        id: String,
        idempotency_key: Option<String>,
    },
    /// Live append of one message to a dispatched Task.
    Append {
        id: String,
        request: protocol::TaskControlRequest,
    },
    /// Graceful close of a live dispatched Task.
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
