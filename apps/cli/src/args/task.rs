//! Task argument groups: inline `submit`, `update <task-id>` edits, and live control.

use clap::Args;
use protocol::{
    valid_control_request_id, CompletionPolicy, ControlOperation, Dependency, ExecutorKind,
    SpaceId, TaskControlRequest, TaskDefinition, TaskExecution, TaskId, TaskPriority, TaskRouting,
    TaskRoutingUpdate, WorkerId, MAX_WORKER_CAPABILITIES,
};

use super::locator::{
    canonical_role, canonical_space, canonical_task, canonical_worker, capability_name,
    executor_name, task_handle, tokens,
};
use super::{usage, Command, TasksCommand, UpdateCommand};
use crate::CliError;

const EXECUTOR_KINDS: &[&str] = &["claude", "codex", "pi", "acp", "process"];
const COMPLETION_POLICIES: &[&str] = &["auto", "manual"];
const PRIORITIES: &[&str] = &["high", "normal", "low"];

/// `submit`: a full TaskDefinition file, or an inline definition.
#[derive(Args)]
pub(super) struct SubmitArgs {
    /// Key that makes a retried submission safe; generated when omitted
    #[arg(long)]
    idempotency_key: Option<String>,
    /// Inherit defaults and prepend the Role’s Named Prompt at submission
    #[arg(long, value_name = "NAME", allow_hyphen_values = true, value_parser = canonical_role)]
    role: Option<protocol::RoleName>,
    /// Readable Chat handle, unique among active Tasks in the Space
    #[arg(long, value_name = "HANDLE", allow_hyphen_values = true, value_parser = task_handle)]
    handle: Option<protocol::TaskHandle>,
    /// Claim priority: high, normal or low
    #[arg(long, value_name = "PRIORITY", value_parser = tokens(PRIORITIES, TaskPriority::parse))]
    priority: Option<TaskPriority>,
    /// TaskDefinition JSON instead of inline fields; --role, --handle and --priority can override it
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
    pub(super) title: Option<String>,
    /// Task prompt (optional when --role supplies a Named Prompt)
    #[arg(long, allow_hyphen_values = true)]
    pub(super) prompt: Option<String>,
    /// Group under this parent; does not delay execution
    #[arg(long, value_parser = canonical_task)]
    parent_task_id: Option<TaskId>,
    /// Record the source Task for provenance, not a dependency
    #[arg(long, value_parser = canonical_task)]
    source_task_id: Option<TaskId>,
    /// Wait for this sibling to finish, not just go idle (repeatable)
    #[arg(long = "depends-on", value_name = "ID", value_parser = canonical_task)]
    pub(super) dependencies: Vec<TaskId>,
    /// Wait for durable idle settlement or Finish, not an interrupt (repeatable)
    #[arg(long = "depends-on-idle", value_name = "ID", value_parser = canonical_task)]
    pub(super) dependencies_idle: Vec<TaskId>,
    /// Space ID (defaults to the Role’s Space or general)
    #[arg(long, value_name = "ID", value_parser = canonical_space)]
    pub(super) space: Option<SpaceId>,
    /// Label for grouping, not a scheduling requirement (repeatable)
    #[arg(long = "tag")]
    tags: Vec<String>,
    /// Hard requirement: Workers must provide every listed capability (repeatable)
    #[arg(long = "capability", value_name = "NAME", value_parser = capability_name)]
    pub(super) capabilities: Vec<String>,
    /// JSON input supplied to the Task
    #[arg(long, value_name = "JSON", value_parser = json_value)]
    input: Option<serde_json::Value>,
    /// JSON describing the desired output; the Hub does not grade it
    #[arg(long, value_name = "JSON", value_parser = json_value)]
    expected_output: Option<serde_json::Value>,
    /// Reference for Task context, not a Deliverable Link (repeatable)
    #[arg(long = "ref", value_name = "STRING")]
    refs: Vec<String>,
    /// Soft Worker preference; another eligible Worker can claim
    #[arg(long, value_name = "WORKER_ID", value_parser = canonical_worker)]
    pub(super) preferred_worker_id: Option<WorkerId>,
    /// Soft Executor preference (claude, codex, pi, acp, process); other kinds may claim
    #[arg(long, value_name = "KIND", value_parser = tokens(EXECUTOR_KINDS, ExecutorKind::parse))]
    pub(super) preferred_executor_kind: Option<ExecutorKind>,
    /// Soft named ACP Executor instance preference
    #[arg(long, value_name = "NAME", value_parser = executor_name)]
    pub(super) preferred_executor_name: Option<String>,
    /// Soft model preference passed verbatim to the Harness, not a claim constraint
    #[arg(long, value_name = "MODEL")]
    preferred_model: Option<String>,
    /// Whole execution limit in seconds, including idle time and graceful drain
    #[arg(long, value_name = "N")]
    timeout_seconds: Option<u64>,
    /// auto (default unless inherited) closes on the next ordinary Round settlement and releases the Slot on Finish.
    /// After interruption the Task stays idle and retains its Slot. With manual the Task stays idle for Chat or append (PRs, standing reviewers)
    #[arg(long, value_name = "POLICY", value_parser = tokens(COMPLETION_POLICIES, CompletionPolicy::parse))]
    pub(super) completion_policy: Option<CompletionPolicy>,
}

impl SubmitArgs {
    pub(super) fn resolve(self) -> Result<TasksCommand, CliError> {
        let definition = match self.file {
            Some(_) => None,
            None => {
                let allow_missing_prompt = self.role.is_some();
                if !allow_missing_prompt && self.inline.prompt.is_none() {
                    return Err(usage("submit requires --file or both --title and --prompt"));
                }
                Some(Box::new(self.inline.definition(allow_missing_prompt)?))
            }
        };
        Ok(TasksCommand::Submit {
            file: self.file,
            idempotency_key: self.idempotency_key,
            definition,
            role: self.role,
            handle: self.handle,
            priority: self.priority,
        })
    }
}

impl InlineTask {
    fn definition(self, allow_missing_prompt: bool) -> Result<TaskDefinition, CliError> {
        let presence = protocol::TaskDefinitionPresence {
            space_id: self.space.is_some(),
            priority: false,
            routing_required_capabilities: !self.capabilities.is_empty(),
            routing_preferred_worker_id: self.preferred_worker_id.is_some(),
            routing_preferred_executor_kind: self.preferred_executor_kind.is_some(),
            routing_preferred_executor_name: self.preferred_executor_name.is_some(),
            execution_preferred_model: self.preferred_model.is_some(),
            execution_timeout_seconds: self.timeout_seconds.is_some(),
            execution_completion_policy: self.completion_policy.is_some(),
            execution_parameters: false,
        };
        let Some(title) = self.title else {
            return Err(usage("submit requires --file or both --title and --prompt"));
        };
        let prompt = match self.prompt {
            Some(prompt) => prompt,
            None if allow_missing_prompt => String::new(),
            None => return Err(usage("submit requires --file or both --title and --prompt")),
        };
        Ok(TaskDefinition {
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
            priority: Default::default(),
            tags: self.tags,
            title,
            prompt,
            input: self.input,
            expected_output: self.expected_output,
            external_references: self.refs,
            routing: TaskRouting {
                required_capabilities: bounded(self.capabilities)?,
                preferred_worker_id: self.preferred_worker_id,
                preferred_executor_kind: self.preferred_executor_kind,
                preferred_executor_name: self.preferred_executor_name,
            },
            execution: TaskExecution {
                preferred_model: self.preferred_model,
                timeout_seconds: self.timeout_seconds,
                completion_policy: self.completion_policy.unwrap_or_default(),
                parameters: serde_json::Map::new(),
            },
            metadata: serde_json::Map::new(),
            role: None,
            handle: None,
            presence,
        })
    }
}

/// The editable fields of `update <task-id>`; each value flag conflicts with its clear flag.
#[derive(Args)]
pub(super) struct TaskEdit {
    /// Replace the unclaimed Task’s title
    #[arg(long, allow_hyphen_values = true)]
    pub(super) title: Option<String>,
    /// Replace the unclaimed Task’s instructions
    #[arg(long, allow_hyphen_values = true)]
    pub(super) prompt: Option<String>,
    /// Task Space, Role default or webhook Space filter
    #[arg(long, value_name = "ID", value_parser = canonical_space)]
    pub(super) space: Option<SpaceId>,
    /// Claim priority: high, normal or low
    #[arg(long, value_name = "PRIORITY", value_parser = tokens(PRIORITIES, TaskPriority::parse))]
    pub(super) priority: Option<TaskPriority>,
    /// Readable Chat handle, unique among active Tasks in the Space
    #[arg(long, value_name = "HANDLE", value_parser = task_handle, conflicts_with = "clear_handle")]
    pub(super) handle: Option<protocol::TaskHandle>,
    /// Clear the readable Task handle
    #[arg(long, conflicts_with = "handle")]
    pub(super) clear_handle: bool,
    /// Replace all dependencies with the supplied list; this sibling must finish (repeatable)
    #[arg(long = "depends-on", value_name = "ID", value_parser = canonical_task)]
    pub(super) dependencies: Option<Vec<TaskId>>,
    /// Wait for durable idle settlement or Finish, not an interrupt. Replaces the whole list together with --depends-on
    #[arg(long = "depends-on-idle", value_name = "ID", value_parser = canonical_task)]
    pub(super) dependencies_idle: Option<Vec<TaskId>>,
    /// Replace hard requirements (repeatable); for worker-config, replace capabilities offered
    #[arg(long = "capability", value_name = "NAME", value_parser = capability_name)]
    pub(super) capabilities: Option<Vec<String>>,
    /// Remove all required capabilities
    #[arg(long, conflicts_with = "capabilities")]
    pub(super) clear_capabilities: bool,
    /// Soft Worker preference; other eligible Workers may claim
    #[arg(long, value_name = "WORKER_ID", value_parser = canonical_worker)]
    pub(super) preferred_worker_id: Option<WorkerId>,
    /// Remove the Worker preference
    #[arg(long, conflicts_with = "preferred_worker_id")]
    pub(super) clear_preferred_worker: bool,
    /// Soft Executor preference (claude, codex, pi, acp, process); other kinds may claim
    #[arg(long, value_name = "KIND", value_parser = tokens(EXECUTOR_KINDS, ExecutorKind::parse))]
    pub(super) preferred_executor_kind: Option<ExecutorKind>,
    /// Remove the Executor kind preference
    #[arg(long, conflicts_with = "preferred_executor_kind")]
    pub(super) clear_preferred_executor_kind: bool,
    /// Soft preference for a named ACP instance
    #[arg(long, value_name = "NAME", value_parser = executor_name)]
    pub(super) preferred_executor_name: Option<String>,
    /// Remove the named ACP instance preference
    #[arg(long, conflicts_with = "preferred_executor_name")]
    pub(super) clear_preferred_executor_name: bool,
    /// auto closes on the next ordinary Round settlement and releases the Slot on Finish.
    /// After interruption the Task stays idle and retains its Slot. With manual the Task stays idle for Chat or append (PRs, standing reviewers)
    #[arg(long, value_name = "POLICY", value_parser = tokens(COMPLETION_POLICIES, CompletionPolicy::parse))]
    pub(super) completion_policy: Option<CompletionPolicy>,
}

impl TaskEdit {
    /// Every edit flag and whether it was given, for target checks.
    pub(super) fn given(&self) -> [(&'static str, bool); 17] {
        [
            ("--title", self.title.is_some()),
            ("--prompt", self.prompt.is_some()),
            ("--space", self.space.is_some()),
            ("--priority", self.priority.is_some()),
            ("--handle", self.handle.is_some()),
            ("--clear-handle", self.clear_handle),
            ("--depends-on", self.dependencies.is_some()),
            ("--depends-on-idle", self.dependencies_idle.is_some()),
            ("--capability", self.capabilities.is_some()),
            ("--clear-capabilities", self.clear_capabilities),
            ("--preferred-worker-id", self.preferred_worker_id.is_some()),
            ("--clear-preferred-worker", self.clear_preferred_worker),
            (
                "--preferred-executor-kind",
                self.preferred_executor_kind.is_some(),
            ),
            (
                "--clear-preferred-executor-kind",
                self.clear_preferred_executor_kind,
            ),
            (
                "--preferred-executor-name",
                self.preferred_executor_name.is_some(),
            ),
            (
                "--clear-preferred-executor-name",
                self.clear_preferred_executor_name,
            ),
            ("--completion-policy", self.completion_policy.is_some()),
        ]
    }

    pub(super) fn take_routing(&mut self) -> Result<TaskRoutingUpdate, CliError> {
        let required_capabilities = if self.clear_capabilities {
            Some(Vec::new())
        } else {
            self.capabilities.take().map(bounded).transpose()?
        };
        Ok(TaskRoutingUpdate {
            required_capabilities,
            preferred_worker_id: clearable(
                self.preferred_worker_id.take(),
                self.clear_preferred_worker,
            ),
            preferred_executor_kind: clearable(
                self.preferred_executor_kind,
                self.clear_preferred_executor_kind,
            ),
            preferred_executor_name: clearable(
                self.preferred_executor_name.take(),
                self.clear_preferred_executor_name,
            ),
        })
    }

    pub(super) fn into_update(
        mut self,
        id: String,
        idempotency_key: Option<String>,
        file: Option<String>,
    ) -> Result<UpdateCommand, CliError> {
        if file.is_none() && !self.given().iter().any(|(_, given)| *given) {
            return Err(usage(
                "update <task-id> requires at least one of --title, --prompt, --space, \
                 --priority, --handle, --clear-handle, --depends-on, --depends-on-idle, \
                 --completion-policy, --file, or a routing flag",
            ));
        }
        let routing = self.take_routing()?;
        let dependencies = if self.dependencies.is_none() && self.dependencies_idle.is_none() {
            None
        } else {
            Some(
                self.dependencies
                    .unwrap_or_default()
                    .into_iter()
                    .map(Dependency::finished)
                    .chain(
                        self.dependencies_idle
                            .unwrap_or_default()
                            .into_iter()
                            .map(Dependency::idle),
                    )
                    .collect(),
            )
        };
        Ok(UpdateCommand::Task {
            id,
            idempotency_key,
            dependencies,
            space_id: self.space,
            priority: self.priority,
            title: self.title,
            prompt: self.prompt,
            handle: clearable(self.handle, self.clear_handle),
            routing: Box::new(routing),
            completion_policy: self.completion_policy,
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

/// Build a live `append` (with a message), `pause` (Interrupt), or graceful `close`
/// request.
///
/// A missing `--request-id` becomes a fresh ID; repeating an uncertain request with the same
/// ID is safe because the Worker answers a repeated ID instead of applying it twice.
/// `after_round` is an append-only compare-and-act guard enforced at the serialized Worker
/// boundary; it is never a guarantee that the message starts a new Round.
pub(super) fn control(
    id: String,
    request_id: Option<String>,
    operation: ControlOperation,
    message: Option<String>,
    after_round: Option<u32>,
    wait: bool,
    timeout_seconds: Option<u64>,
) -> Result<Command, CliError> {
    if (wait || timeout_seconds.is_some()) && operation != ControlOperation::Append {
        return Err(usage("--wait and --timeout apply only to a live append"));
    }
    let request_id = request_id.unwrap_or_else(|| format!("cli_{}", uuid::Uuid::new_v4().simple()));
    let request = match operation {
        ControlOperation::Append => {
            let message = message.ok_or_else(|| usage("an append request must carry a message"))?;
            TaskControlRequest::Append {
                request_id,
                message,
                after_round,
            }
        }
        ControlOperation::Interrupt => {
            if message.is_some() || after_round.is_some() {
                return Err(usage(
                    "an interrupt request must not carry a message or afterRound",
                ));
            }
            TaskControlRequest::Interrupt { request_id }
        }
        ControlOperation::Close => {
            if message.is_some() || after_round.is_some() {
                return Err(usage(
                    "a close request must not carry a message or afterRound",
                ));
            }
            TaskControlRequest::Close { request_id }
        }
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
        ControlOperation::Interrupt => TasksCommand::Pause { id, request },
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

fn json_value(raw: &str) -> Result<serde_json::Value, String> {
    serde_json::from_str(raw).map_err(|error| format!("must be a JSON value: {error}"))
}
