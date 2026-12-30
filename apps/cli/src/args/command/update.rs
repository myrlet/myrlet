//! Update command model, including local `worker-config` mutations.

use protocol::{PermissionTier, TaskRoutingUpdate};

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

/// A file supplies the entire blueprint. Inline flags edit the current Role.
pub enum RoleUpdate {
    Replace(protocol::PutRoleRequest),
    Patch {
        description: Option<String>,
        prompt_key: Option<String>,
        space_id: Option<protocol::SpaceId>,
        priority: Option<protocol::TaskPriority>,
        tags: Vec<String>,
        routing: TaskRoutingUpdate,
        preferred_model: Option<String>,
        timeout_seconds: Option<u64>,
        completion_policy: Option<protocol::CompletionPolicy>,
    },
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
        update: Box<RoleUpdate>,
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
