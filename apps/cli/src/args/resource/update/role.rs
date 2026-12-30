//! `update role:<name>` resolution.

use super::UpdateArgs;
use crate::args::{read_json_file, usage, RoleUpdate, UpdateCommand};
use crate::CliError;

impl UpdateArgs {
    pub(crate) fn resolve_role(mut self, id: String) -> Result<UpdateCommand, CliError> {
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
        let update = if let Some(path) = self.file {
            if inline_given {
                return Err(usage(
                    "update role:<name> accepts either --file or inline role flags, not both",
                ));
            }
            RoleUpdate::Replace(read_json_file(&path)?)
        } else {
            if !inline_given {
                return Err(usage(
                    "update role:<name> requires --file or at least one role field flag",
                ));
            }
            RoleUpdate::Patch {
                routing: self.task.take_routing()?,
                description: self.description,
                prompt_key: self.prompt_key,
                space_id: self.task.space,
                priority: self.task.priority,
                tags: self.tags,
                preferred_model: self.preferred_model,
                timeout_seconds: self.timeout_seconds,
                completion_policy: self.task.completion_policy,
            }
        };
        Ok(UpdateCommand::Role {
            name: id,
            update: Box::new(update),
        })
    }
}
