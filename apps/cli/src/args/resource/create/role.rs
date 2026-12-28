//! `create role:<name>` resolution.

use protocol::{PutRoleRequest, TaskExecution, TaskRouting, MAX_WORKER_CAPABILITIES};

use super::CreateArgs;
use crate::args::resource::helpers::reject;
use crate::args::{read_json_file, usage, CreateCommand};
use crate::CliError;

impl CreateArgs {
    pub(crate) fn resolve_role(self, id: String) -> Result<CreateCommand, CliError> {
        let name = ("--name", self.name.is_some());
        let local = ("--local", self.local);
        reject(
            "create role:<name>",
            &[
                ("--title", self.title.is_some()),
                ("--prompt", self.prompt.is_some()),
                name,
                local,
            ],
        )?;
        reject(
            "create role:<name>",
            &[
                ("--next-trigger-at-ms", self.next_trigger_at_ms.is_some()),
                (
                    "--repeat-every-seconds",
                    self.repeat_every_seconds.is_some(),
                ),
                ("--disabled", self.disabled),
            ],
        )?;
        let inline_given = self.prompt_key.is_some()
            || !self.tags.is_empty()
            || !self.capabilities.is_empty()
            || self.preferred_worker_id.is_some()
            || self.preferred_executor_kind.is_some()
            || self.preferred_executor_name.is_some()
            || self.preferred_model.is_some()
            || self.timeout_seconds.is_some()
            || self.completion_policy.is_some()
            || self.priority.is_some()
            || self.description.is_some()
            || self.space.is_some();
        let request: PutRoleRequest = if let Some(path) = self.file {
            if inline_given {
                return Err(usage(
                    "create role:<name> accepts either --file or inline role flags, not both",
                ));
            }
            read_json_file(&path)?
        } else {
            if self.capabilities.len() > MAX_WORKER_CAPABILITIES {
                return Err(usage(format!(
                    "--capability accepts at most {MAX_WORKER_CAPABILITIES} names, got {}",
                    self.capabilities.len()
                )));
            }
            PutRoleRequest {
                name: None,
                description: self.description.unwrap_or_default(),
                prompt_key: self.prompt_key,
                space_id: self.space,
                priority: self.priority.unwrap_or_default(),
                tags: self.tags,
                routing: TaskRouting {
                    required_capabilities: self.capabilities,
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
            }
        };
        Ok(CreateCommand::Role {
            name: id,
            request: Box::new(request),
        })
    }
}
