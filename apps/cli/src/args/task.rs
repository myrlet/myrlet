//! Task argument groups: inline `submit`, `update <task-id>` edits, and live control.

use clap::Args;
use protocol::{
    valid_control_request_id, AppendDelivery, CompletionPolicy, ControlOperation, Dependency,
    ExecutorKind, SpaceId, TaskControlRequest, TaskDefinition, TaskExecution, TaskId, TaskRouting,
    TaskRoutingUpdate, WorkerId, MAX_WORKER_CAPABILITIES,
};

use super::locator::{capability_name, tokens, worker_id};
use super::{usage, Command, TasksCommand, UpdateCommand};
use crate::CliError;

const EXECUTOR_KINDS: &[&str] = &["claude", "codex", "pi", "process"];
const COMPLETION_POLICIES: &[&str] = &["auto", "manual"];

/// `submit`: a full TaskDefinition file, or an inline definition.
#[derive(Args)]
pub(super) struct SubmitArgs {
    /// Key that makes a retried submission safe; generated when omitted
    #[arg(long)]
    idempotency_key: Option<String>,
    /// Full TaskDefinition JSON file; excludes every inline flag
    #[arg(long, conflicts_with = "inline")]
    file: Option<String>,
    #[command(flatten)]
    inline: InlineTask,
}

#[derive(Args)]
#[group(id = "inline", multiple = true)]
struct InlineTask {
    /// Task title
    #[arg(long, required_unless_present = "file", allow_hyphen_values = true)]
    title: Option<String>,
    /// Task prompt
    #[arg(long, required_unless_present = "file", allow_hyphen_values = true)]
    prompt: Option<String>,
    #[arg(long)]
    parent_task_id: Option<TaskId>,
    #[arg(long)]
    source_task_id: Option<TaskId>,
    /// Sibling dependency satisfied when the Task finishes (repeatable)
    #[arg(long = "depends-on", value_name = "ID")]
    dependencies: Vec<TaskId>,
    /// Sibling dependency satisfied by a durable idle Round or Finish (repeatable)
    #[arg(long = "depends-on-idle", value_name = "ID")]
    dependencies_idle: Vec<TaskId>,
    /// Space ID (default general)
    #[arg(long, value_name = "ID")]
    space: Option<SpaceId>,
    /// Tag (repeatable)
    #[arg(long = "tag")]
    tags: Vec<String>,
    /// Required capability from the Hub list (repeatable)
    #[arg(long = "capability", value_name = "NAME", value_parser = capability_name)]
    capabilities: Vec<String>,
    /// Input as a JSON value
    #[arg(long, value_name = "JSON", value_parser = json_value)]
    input: Option<serde_json::Value>,
    /// Expected output as a JSON value
    #[arg(long, value_name = "JSON", value_parser = json_value)]
    expected_output: Option<serde_json::Value>,
    /// External reference (repeatable)
    #[arg(long = "ref", value_name = "STRING")]
    refs: Vec<String>,
    /// Soft Worker preference
    #[arg(long, value_name = "WORKER_ID", value_parser = canonical_worker)]
    preferred_worker_id: Option<WorkerId>,
    /// Soft role preference
    #[arg(long, value_name = "ROLE", value_parser = role)]
    preferred_role: Option<String>,
    /// Soft Executor preference
    #[arg(long, value_name = "KIND", value_parser = tokens(EXECUTOR_KINDS, ExecutorKind::parse))]
    preferred_executor_kind: Option<ExecutorKind>,
    /// Native model, passed verbatim; omit for the Harness default
    #[arg(long, value_name = "MODEL")]
    preferred_model: Option<String>,
    #[arg(long, value_name = "N")]
    timeout_seconds: Option<u64>,
    #[arg(long, value_name = "POLICY", value_parser = tokens(COMPLETION_POLICIES, CompletionPolicy::parse))]
    completion_policy: Option<CompletionPolicy>,
}

impl SubmitArgs {
    pub(super) fn resolve(self) -> Result<TasksCommand, CliError> {
        let definition = match self.file {
            Some(_) => None,
            None => Some(Box::new(self.inline.definition()?)),
        };
        Ok(TasksCommand::Submit {
            file: self.file,
            idempotency_key: self.idempotency_key,
            definition,
        })
    }
}

impl InlineTask {
    fn definition(self) -> Result<TaskDefinition, CliError> {
        let (Some(title), Some(prompt)) = (self.title, self.prompt) else {
            return Err(usage("submit requires --file or both --title and --prompt"));
        };
        Ok(TaskDefinition {
            kind: Default::default(),
            client_ref: None,
            parent_task_id: self.parent_task_id,
            source_task_id: self.source_task_id,
            dependencies: self
                .dependencies
                .into_iter()
                .map(Dependency::finished)
                .chain(self.dependencies_idle.into_iter().map(Dependency::idle))
                .collect(),
            space_id: self.space.unwrap_or_else(protocol::default_space_id),
            tags: self.tags,
            title,
            prompt,
            input: self.input,
            expected_output: self.expected_output,
            external_references: self.refs,
            routing: TaskRouting {
                required_capabilities: bounded(self.capabilities)?,
                preferred_worker_id: self.preferred_worker_id,
                preferred_role: self.preferred_role,
                preferred_executor_kind: self.preferred_executor_kind,
            },
            execution: TaskExecution {
                preferred_model: self.preferred_model,
                timeout_seconds: self.timeout_seconds,
                completion_policy: self.completion_policy.unwrap_or_default(),
                parameters: serde_json::Map::new(),
            },
            trigger_at_ms: None,
            repeat_every_seconds: None,
            repeat: false,
            metadata: serde_json::Map::new(),
        })
    }
}

/// The editable fields of `update <task-id>`; each value flag conflicts with its clear flag.
#[derive(Args)]
pub(super) struct TaskEdit {
    /// Set the draft's next trigger (UTC Unix milliseconds, direct Owner only)
    #[arg(long, value_parser = clap::value_parser!(i64).range(0..))]
    trigger_at_ms: Option<i64>,
    /// Remove the trigger time and any interval, keeping the draft
    #[arg(long, conflicts_with_all = ["trigger_at_ms", "repeat_every_seconds"])]
    clear_trigger: bool,
    /// Set the fixed interval on a repeating draft
    #[arg(long, value_parser = clap::value_parser!(i64).range(1..))]
    repeat_every_seconds: Option<i64>,
    /// Leave future successor drafts unscheduled
    #[arg(long, conflicts_with = "repeat_every_seconds")]
    clear_interval: bool,
    /// Enable or disable a successor at release
    #[arg(long, value_name = "BOOL", action = clap::ArgAction::Set)]
    repeat: Option<bool>,
    #[arg(long, allow_hyphen_values = true)]
    title: Option<String>,
    #[arg(long, allow_hyphen_values = true)]
    prompt: Option<String>,
    /// Existing Space ID
    #[arg(long, value_name = "ID")]
    space: Option<SpaceId>,
    /// Replace dependencies with these finished-condition edges (repeatable)
    #[arg(long = "depends-on", value_name = "ID")]
    dependencies: Option<Vec<String>>,
    /// Replace dependencies with these idle-condition edges (repeatable; combine with
    /// --depends-on to replace the whole list)
    #[arg(long = "depends-on-idle", value_name = "ID")]
    dependencies_idle: Option<Vec<String>>,
    /// Replace the required capabilities (repeatable)
    #[arg(long = "capability", value_name = "NAME", value_parser = capability_name)]
    capabilities: Option<Vec<String>>,
    #[arg(long, conflicts_with = "capabilities")]
    clear_capabilities: bool,
    #[arg(long, value_name = "WORKER_ID", value_parser = canonical_worker)]
    preferred_worker_id: Option<WorkerId>,
    #[arg(long, conflicts_with = "preferred_worker_id")]
    clear_preferred_worker: bool,
    #[arg(long, value_name = "ROLE", value_parser = role)]
    preferred_role: Option<String>,
    #[arg(long, conflicts_with = "preferred_role")]
    clear_preferred_role: bool,
    #[arg(long, value_name = "KIND", value_parser = tokens(EXECUTOR_KINDS, ExecutorKind::parse))]
    preferred_executor_kind: Option<ExecutorKind>,
    #[arg(long, conflicts_with = "preferred_executor_kind")]
    clear_preferred_executor_kind: bool,
    #[arg(long, value_name = "POLICY", value_parser = tokens(COMPLETION_POLICIES, CompletionPolicy::parse))]
    completion_policy: Option<CompletionPolicy>,
}

impl TaskEdit {
    /// Every edit flag and whether it was given, for target checks.
    pub(super) fn given(&self) -> [(&'static str, bool); 19] {
        [
            ("--trigger-at-ms", self.trigger_at_ms.is_some()),
            ("--clear-trigger", self.clear_trigger),
            (
                "--repeat-every-seconds",
                self.repeat_every_seconds.is_some(),
            ),
            ("--clear-interval", self.clear_interval),
            ("--repeat", self.repeat.is_some()),
            ("--title", self.title.is_some()),
            ("--prompt", self.prompt.is_some()),
            ("--space", self.space.is_some()),
            ("--depends-on", self.dependencies.is_some()),
            ("--depends-on-idle", self.dependencies_idle.is_some()),
            ("--capability", self.capabilities.is_some()),
            ("--clear-capabilities", self.clear_capabilities),
            ("--preferred-worker-id", self.preferred_worker_id.is_some()),
            ("--clear-preferred-worker", self.clear_preferred_worker),
            ("--preferred-role", self.preferred_role.is_some()),
            ("--clear-preferred-role", self.clear_preferred_role),
            (
                "--preferred-executor-kind",
                self.preferred_executor_kind.is_some(),
            ),
            (
                "--clear-preferred-executor-kind",
                self.clear_preferred_executor_kind,
            ),
            ("--completion-policy", self.completion_policy.is_some()),
        ]
    }

    pub(super) fn into_update(
        self,
        id: String,
        idempotency_key: Option<String>,
        file: Option<String>,
    ) -> Result<UpdateCommand, CliError> {
        if file.is_none() && !self.given().iter().any(|(_, given)| *given) {
            return Err(usage(
                "update <task-id> requires at least one of --title, --prompt, --space, \
                 --depends-on, --depends-on-idle, --completion-policy, --file, a schedule flag, \
                 or a routing flag",
            ));
        }
        let dependencies = if self.dependencies.is_none() && self.dependencies_idle.is_none() {
            None
        } else {
            Some(
                self.dependencies
                    .unwrap_or_default()
                    .into_iter()
                    .map(|id| Dependency::finished(TaskId::new(id)))
                    .chain(
                        self.dependencies_idle
                            .unwrap_or_default()
                            .into_iter()
                            .map(|id| Dependency::idle(TaskId::new(id))),
                    )
                    .collect(),
            )
        };
        let required_capabilities = if self.clear_capabilities {
            Some(Vec::new())
        } else {
            self.capabilities.map(bounded).transpose()?
        };
        Ok(UpdateCommand::Task {
            id,
            idempotency_key,
            dependencies,
            space_id: self.space,
            title: self.title,
            prompt: self.prompt,
            routing: Box::new(TaskRoutingUpdate {
                required_capabilities,
                preferred_worker_id: clearable(
                    self.preferred_worker_id,
                    self.clear_preferred_worker,
                ),
                preferred_role: clearable(self.preferred_role, self.clear_preferred_role),
                preferred_executor_kind: clearable(
                    self.preferred_executor_kind,
                    self.clear_preferred_executor_kind,
                ),
            }),
            completion_policy: self.completion_policy,
            trigger_at_ms: clearable(self.trigger_at_ms, self.clear_trigger),
            repeat_every_seconds: clearable(
                self.repeat_every_seconds,
                self.clear_trigger || self.clear_interval,
            ),
            repeat: self.repeat,
            file,
        })
    }
}

/// `None` leaves a routing field unchanged; `Some(None)` clears it.
fn clearable<T>(value: Option<T>, clear: bool) -> Option<Option<T>> {
    if clear {
        Some(None)
    } else {
        value.map(Some)
    }
}

/// A replaced capability list stays within the protocol bound.
fn bounded(names: Vec<String>) -> Result<Vec<String>, CliError> {
    if names.len() > MAX_WORKER_CAPABILITIES {
        return Err(usage(format!(
            "--capability accepts at most {MAX_WORKER_CAPABILITIES} names, got {}",
            names.len()
        )));
    }
    Ok(names)
}

/// Build a live `append` (with a message) or graceful `close` (without one) request.
///
/// A missing `--request-id` becomes a fresh ID; repeating an uncertain request with the same
/// ID is safe because the Worker answers a repeated ID instead of applying it twice.
/// `after_round` is an append-only compare-and-act guard enforced at the serialized Worker
/// boundary; it is never a guarantee that the message starts a new Round.
pub(super) fn control(
    id: String,
    request_id: Option<String>,
    message: Option<String>,
    steer: bool,
    after_round: Option<u32>,
    wait: bool,
    timeout_seconds: Option<u64>,
) -> Result<Command, CliError> {
    if (wait || timeout_seconds.is_some()) && message.is_none() {
        return Err(usage("--wait and --timeout apply only to a live append"));
    }
    let (operation, delivery) = match message {
        Some(_) if steer => (ControlOperation::Append, Some(AppendDelivery::Steer)),
        Some(_) => (ControlOperation::Append, Some(AppendDelivery::FollowUp)),
        None => (ControlOperation::Close, None),
    };
    let request = TaskControlRequest {
        request_id: request_id.unwrap_or_else(|| format!("cli_{}", uuid::Uuid::new_v4().simple())),
        operation,
        message,
        delivery,
        after_round,
        source_task_id: None,
    };
    request
        .validate()
        .map_err(|error| usage(format!("{}: {error}", operation.as_str())))?;
    Ok(Command::Tasks(match operation {
        ControlOperation::Append => TasksCommand::Append {
            id,
            request,
            wait,
            timeout_seconds,
        },
        ControlOperation::Close => TasksCommand::Close { id, request },
    }))
}

/// Most Task IDs one targeted wait accepts; bounds a polling round's aggregate read fan-out.
pub(super) const MAX_WATCH_TARGETS: usize = 64;

/// A targeted wait names each Task once, within the bounded target list.
pub(super) fn distinct(targets: &[String]) -> Result<(), CliError> {
    if targets.len() > MAX_WATCH_TARGETS {
        return Err(usage(format!(
            "watch accepts at most {MAX_WATCH_TARGETS} Task IDs, got {}",
            targets.len()
        )));
    }
    for (index, target) in targets.iter().enumerate() {
        if targets[..index].contains(target) {
            return Err(usage(format!(
                "watch target {target:?} is listed more than once"
            )));
        }
    }
    Ok(())
}

pub(super) fn request_id(raw: &str) -> Result<String, String> {
    if !valid_control_request_id(raw) {
        return Err("must be 1-64 characters of [A-Za-z0-9_-]".to_string());
    }
    Ok(raw.to_string())
}

fn canonical_worker(raw: &str) -> Result<WorkerId, String> {
    worker_id(raw).map(WorkerId::new)
}

fn role(raw: &str) -> Result<String, String> {
    if raw.trim().is_empty() {
        return Err("must not be empty; use --clear-preferred-role to clear it".to_string());
    }
    Ok(raw.to_string())
}

fn json_value(raw: &str) -> Result<serde_json::Value, String> {
    serde_json::from_str(raw).map_err(|error| format!("must be a JSON value: {error}"))
}
