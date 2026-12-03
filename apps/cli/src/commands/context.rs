//! Executes prompt/skill catalog and binding commands.

use std::io::Write;
use std::path::Path;

use myrlet_client::Client;
use myrlet_protocol::{PutPromptRequest, PutSkillRequest, SetBindingsRequest, SkillFile};

use super::{render, runtime};
use crate::args::{BindingsCommand, PromptsCommand, SkillsCommand};
use crate::output;
use crate::CliError;

type NativeClient = Client;

pub(super) async fn prompts<W: Write>(
    client: &NativeClient,
    command: PromptsCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        PromptsCommand::List => {
            let list = client.list_prompts().await.map_err(runtime)?;
            render(stdout, &list, json, |out| output::prompt_list(out, &list))
        }
        PromptsCommand::Read { name } => {
            let prompt = client.get_prompt(&name).await.map_err(runtime)?;
            render(stdout, &prompt, json, |out| {
                output::prompt_record(out, &prompt)
            })
        }
        PromptsCommand::Put { name, file } => {
            let text = std::fs::read_to_string(&file).map_err(|error| {
                CliError::Runtime(format!("prompt file {file:?} could not be read: {error}"))
            })?;
            let prompt = client
                .put_prompt(&name, &PutPromptRequest { text })
                .await
                .map_err(runtime)?;
            render(stdout, &prompt, json, |out| {
                output::prompt_record(out, &prompt)
            })
        }
    }
}

pub(super) async fn skills<W: Write>(
    client: &NativeClient,
    command: SkillsCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        SkillsCommand::List => {
            let list = client.list_skills().await.map_err(runtime)?;
            render(stdout, &list, json, |out| output::skill_list(out, &list))
        }
        SkillsCommand::Read { name } => {
            let skill = client.get_skill(&name).await.map_err(runtime)?;
            render(stdout, &skill, json, |out| {
                output::skill_record(out, &skill)
            })
        }
        SkillsCommand::Put { name, directory } => {
            let files = collect_skill_files(Path::new(&directory))?;
            let skill = client
                .put_skill(
                    &name,
                    &PutSkillRequest {
                        files,
                        description: None,
                    },
                )
                .await
                .map_err(runtime)?;
            render(stdout, &skill, json, |out| {
                output::skill_record(out, &skill)
            })
        }
    }
}

pub(super) async fn bindings<W: Write>(
    client: &NativeClient,
    command: BindingsCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        BindingsCommand::Show { scope } => {
            let binding = client.get_bindings(&scope).await.map_err(runtime)?;
            render(stdout, &binding, json, |out| {
                output::binding_record(out, &binding)
            })
        }
        BindingsCommand::Set {
            scope,
            prompts,
            skills,
        } => {
            let binding = client
                .set_bindings(&scope, &SetBindingsRequest { prompts, skills })
                .await
                .map_err(runtime)?;
            render(stdout, &binding, json, |out| {
                output::binding_record(out, &binding)
            })
        }
    }
}

/// Read every regular file under `root`, rejecting symlinks and non-UTF-8 contents.
fn collect_skill_files(root: &Path) -> Result<Vec<SkillFile>, CliError> {
    let metadata = std::fs::symlink_metadata(root).map_err(|error| {
        CliError::Runtime(format!(
            "skill directory {root:?} could not be read: {error}"
        ))
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(CliError::Runtime(format!(
            "skill directory {root:?} must be a real, non-symlink directory"
        )));
    }
    let mut files = Vec::new();
    collect_dir(root, Path::new(""), &mut files)?;
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

fn collect_dir(root: &Path, relative: &Path, files: &mut Vec<SkillFile>) -> Result<(), CliError> {
    let directory = root.join(relative);
    let entries = std::fs::read_dir(&directory).map_err(|error| {
        CliError::Runtime(format!(
            "skill directory {directory:?} could not be read: {error}"
        ))
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| CliError::Runtime(error.to_string()))?;
        let path = entry.path();
        let name = entry.file_name();
        let relative_path = relative.join(&name);
        let metadata = std::fs::symlink_metadata(&path).map_err(|error| {
            CliError::Runtime(format!("skill file {path:?} could not be read: {error}"))
        })?;
        if metadata.file_type().is_symlink() {
            return Err(CliError::Runtime(format!(
                "skill file {path:?} must not be a symlink"
            )));
        }
        if metadata.is_dir() {
            collect_dir(root, &relative_path, files)?;
            continue;
        }
        if !metadata.is_file() {
            return Err(CliError::Runtime(format!(
                "skill entry {path:?} must be a regular file or directory"
            )));
        }
        let text = std::fs::read_to_string(&path).map_err(|error| {
            CliError::Runtime(format!(
                "skill file {path:?} must be readable UTF-8 text: {error}"
            ))
        })?;
        files.push(SkillFile {
            path: path_string(&relative_path),
            text,
        });
    }
    Ok(())
}

fn path_string(path: &Path) -> String {
    path.components()
        .filter_map(|component| match component {
            std::path::Component::Normal(value) => value.to_str().map(str::to_owned),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}
