//! `update role:<name>` resolution.

use protocol::{PutRoleRequest, TaskExecution, TaskRouting, MAX_WORKER_CAPABILITIES};

use super::UpdateArgs;
use crate::args::{read_json_file, usage, UpdateCommand};
use crate::CliError;

impl UpdateArgs {
    pub(crate) fn resolve_role(self, id: String) -> Result<UpdateCommand, CliError> {
        let form = "update role:<name>";
        let task = self.task.given();
        let allowed = [
            "--space",
            "--priority",
            "--capability",
            "--clear-capabilities",
            "--preferred-worker-id",
            "--clear-preferred-worker",
            "--preferred-executor-kind",
            "--clear-preferred-executor-kind",
            "--preferred-executor-name",
            "--clear-preferred-executor-name",
            "--completion-policy",
        ];
        if let Some((flag, _)) = task
            .iter()
            .find(|(flag, given)| *given && !allowed.contains(flag))
        {
            return Err(usage(format!("{flag} does not apply to `{form}`")));
        }
        let inline_given = self.description.is_some()
            || self.prompt_key.is_some()
            || !self.tags.is_empty()
            || self.preferred_model.is_some()
            || self.timeout_seconds.is_some()
            || task.iter().any(|(_, given)| *given);
        let request: PutRoleRequest = if let Some(path) = self.file {
            if inline_given {
                return Err(usage(
                    "update role:<name> accepts either --file or inline role flags, not both",
                ));
            }
            read_json_file(&path)?
        } else {
            if !inline_given {
                return Err(usage(
                    "update role:<name> requires --file or at least one role field flag",
                ));
            }
            let capabilities = if self.task.clear_capabilities {
                Vec::new()
            } else {
                self.task.capabilities.clone().unwrap_or_default()
            };
            if capabilities.len() > MAX_WORKER_CAPABILITIES {
                return Err(usage(format!(
                    "--capability accepts at most {MAX_WORKER_CAPABILITIES} names, got {}",
                    capabilities.len()
                )));
            }
            PutRoleRequest {
                name: None,
                description: self.description.unwrap_or_default(),
                prompt_key: self.prompt_key,
                space_id: self.task.space.clone(),
                priority: self.task.priority.unwrap_or_default(),
                tags: self.tags,
                routing: TaskRouting {
                    required_capabilities: capabilities,
                    preferred_worker_id: if self.task.clear_preferred_worker {
                        None
                    } else {
                        self.task.preferred_worker_id.clone()
                    },
                    preferred_executor_kind: if self.task.clear_preferred_executor_kind {
                        None
                    } else {
                        self.task.preferred_executor_kind
                    },
                    preferred_executor_name: if self.task.clear_preferred_executor_name {
                        None
                    } else {
                        self.task.preferred_executor_name.clone()
                    },
                },
                execution: TaskExecution {
                    preferred_model: self.preferred_model,
                    timeout_seconds: self.timeout_seconds,
                    completion_policy: self.task.completion_policy.unwrap_or_default(),
                    parameters: serde_json::Map::new(),
                },
            }
        };
        Ok(UpdateCommand::Role {
            name: id,
            request: Box::new(request),
        })
    }
}
