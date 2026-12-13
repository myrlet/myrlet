//! Typed-locator verbs: `show`, `create`, `update`, `delete`, `approve`, `deny`, `rotate`,
//! and `revoke`.
//!
//! clap parses each verb's flags; this module selects the operation from the locator kind
//! and refuses a flag that does not apply to that kind.

use clap::builder::BoolishValueParser;
use clap::Args;
use protocol::{PermissionTier, SpaceId};

use super::locator::{tokens, Target};
use super::task::TaskEdit;
use super::{usage, AuthCommand, CreateCommand, DeleteCommand, ShowCommand, UpdateCommand};
use crate::CliError;

pub(super) fn show(target: Target) -> Result<ShowCommand, CliError> {
    Ok(match target {
        Target::Task(id) => ShowCommand::Task { id },
        Target::Worker(id) => ShowCommand::Worker { id },
        Target::Space(id) => ShowCommand::Space { id },
        Target::Prompt(id) => ShowCommand::Prompt { id },
        Target::Policy => ShowCommand::Policy,
        other => {
            return Err(unsupported(
                "show",
                &other,
                "<task-id>, worker:<id>, space:<id>, prompt:<scope>, or policy",
            ))
        }
    })
}

pub(super) fn delete(target: Target) -> Result<DeleteCommand, CliError> {
    Ok(match target {
        Target::Space(id) => DeleteCommand::Space { id },
        Target::Prompt(id) => DeleteCommand::Prompt { id },
        Target::Capability(name) => DeleteCommand::Capability { name },
        other => {
            return Err(unsupported(
                "delete",
                &other,
                "space:<id>, prompt:<scope>, or capability:<name>",
            ))
        }
    })
}

/// `create <target>`; each target accepts only its own flags.
#[derive(Args)]
pub(super) struct CreateArgs {
    /// task, space:<id>, capability:<name>, webtoken, or password
    #[arg(value_parser = Target::parse)]
    target: Target,
    /// Draft Task title (required for task)
    #[arg(long, allow_hyphen_values = true, help_heading = "Task")]
    title: Option<String>,
    #[arg(long, allow_hyphen_values = true, help_heading = "Task")]
    prompt: Option<String>,
    /// Space ID (default general)
    #[arg(long, value_name = "ID", help_heading = "Task")]
    space: Option<SpaceId>,
    /// Let the manual trigger also create one successor draft
    #[arg(long, help_heading = "Task")]
    repeat: bool,
    /// Key that makes a retried creation safe; generated when omitted
    #[arg(long, help_heading = "Task")]
    idempotency_key: Option<String>,
    /// Space name (required for space:<id>)
    #[arg(long)]
    name: Option<String>,
    /// Capability description (required for capability:<name>)
    #[arg(long)]
    description: Option<String>,
    /// Run as Hub-local Root (required for webtoken and password)
    #[arg(long)]
    local: bool,
}

impl CreateArgs {
    pub(super) fn resolve(self) -> Result<CreateCommand, CliError> {
        let task = [
            ("--title", self.title.is_some()),
            ("--prompt", self.prompt.is_some()),
            ("--space", self.space.is_some()),
            ("--repeat", self.repeat),
            ("--idempotency-key", self.idempotency_key.is_some()),
        ];
        let name = ("--name", self.name.is_some());
        let description = ("--description", self.description.is_some());
        let local = ("--local", self.local);
        match self.target {
            Target::Task(word) if word == "task" => {
                reject("create task", &[name, description, local])?;
                Ok(CreateCommand::Task {
                    idempotency_key: self.idempotency_key,
                    title: required(self.title, "create task", "--title")?,
                    prompt: self.prompt,
                    space_id: self.space,
                    repeat: self.repeat,
                })
            }
            Target::Space(id) => {
                reject("create space:<id>", &task)?;
                reject("create space:<id>", &[description, local])?;
                Ok(CreateCommand::Space {
                    id,
                    name: required(self.name, "create space:<id>", "--name")?,
                })
            }
            Target::Capability(name_value) => {
                reject("create capability:<name>", &task)?;
                reject("create capability:<name>", &[name, local])?;
                Ok(CreateCommand::Capability {
                    name: name_value,
                    description: required(
                        self.description,
                        "create capability:<name>",
                        "--description",
                    )?,
                })
            }
            target @ (Target::WebToken | Target::Password) => {
                let form = format!("create {}", target.label());
                reject(&form, &task)?;
                reject(&form, &[name, description])?;
                if !self.local {
                    return Err(require_local(&form));
                }
                Ok(match target {
                    Target::WebToken => CreateCommand::WebToken,
                    _ => CreateCommand::Password,
                })
            }
            Target::Prompt(_) => Err(usage(
                "a scope's Prompt slot already exists with the scope; use `update prompt:<scope> \
                 --file <path>` to create or replace it",
            )),
            other => Err(unsupported(
                "create",
                &other,
                "task, space:<id>, capability:<name>, webtoken, or password",
            )),
        }
    }
}

/// `update <target>`; each target accepts only its own flags.
#[derive(Args)]
pub(super) struct UpdateArgs {
    /// <task-id>, worker:<id>, space:<id>, prompt:<scope>, or policy
    #[arg(value_parser = Target::parse)]
    target: Target,
    #[command(flatten, next_help_heading = "Task")]
    task: TaskEdit,
    /// Key that makes a retried Task edit safe; generated when omitted
    #[arg(long, help_heading = "Task")]
    idempotency_key: Option<String>,
    /// Task: JSON object of fields to change; prompt: UTF-8 Markdown file
    #[arg(long, value_name = "PATH")]
    file: Option<String>,
    /// Worker or Space name
    #[arg(long)]
    name: Option<String>,
    #[arg(long, value_name = "TIER", value_parser = tokens(&["worker", "owner"], PermissionTier::parse), help_heading = "Worker")]
    permission_tier: Option<PermissionTier>,
    /// Replace the Worker roles (repeatable)
    #[arg(long = "role", value_name = "ROLE", help_heading = "Worker")]
    roles: Option<Vec<String>>,
    /// Enable or disable automatic Worker approval
    #[arg(long, value_name = "BOOL", value_parser = BoolishValueParser::new(), help_heading = "Policy")]
    auto_approve: Option<bool>,
}

impl UpdateArgs {
    pub(super) fn resolve(self) -> Result<UpdateCommand, CliError> {
        let task = self.task.given();
        let key = ("--idempotency-key", self.idempotency_key.is_some());
        let file = ("--file", self.file.is_some());
        let name = ("--name", self.name.is_some());
        let tier = ("--permission-tier", self.permission_tier.is_some());
        let roles = ("--role", self.roles.is_some());
        let auto_approve = ("--auto-approve", self.auto_approve.is_some());
        let (form, inapplicable): (&str, Vec<_>) = match &self.target {
            Target::Task(_) => ("update <task-id>", vec![name, tier, roles, auto_approve]),
            Target::Worker(_) => ("update worker:<id>", vec![key, file, auto_approve]),
            Target::Space(_) => (
                "update space:<id>",
                vec![key, file, tier, roles, auto_approve],
            ),
            Target::Prompt(_) => (
                "update prompt:<scope>",
                vec![key, name, tier, roles, auto_approve],
            ),
            Target::Policy => ("update policy", vec![key, file, name, tier, roles]),
            other => {
                return Err(unsupported(
                    "update",
                    other,
                    "<task-id>, worker:<id>, space:<id>, prompt:<scope>, or policy",
                ))
            }
        };
        if !matches!(self.target, Target::Task(_)) {
            reject(form, &task)?;
        }
        reject(form, &inapplicable)?;
        Ok(match self.target {
            Target::Task(id) => self.task.into_update(id, self.idempotency_key, self.file)?,
            Target::Worker(id) => {
                if !(name.1 || tier.1 || roles.1) {
                    return Err(usage(
                        "update worker requires --permission-tier, --name, and/or --role",
                    ));
                }
                UpdateCommand::Worker {
                    id,
                    permission_tier: self.permission_tier,
                    name: self.name,
                    roles: self.roles,
                }
            }
            Target::Space(id) => UpdateCommand::Space {
                id,
                name: required(self.name, form, "--name")?,
            },
            Target::Prompt(id) => UpdateCommand::Prompt {
                id,
                file: required(self.file, form, "--file")?,
            },
            _ => UpdateCommand::Policy {
                auto_approve: required(self.auto_approve, form, "--auto-approve")?,
            },
        })
    }
}

pub(super) fn approve(target: Target, local: bool) -> Result<AuthCommand, CliError> {
    match target {
        Target::Worker(_) if local => Err(usage(
            "`--local` is only valid with approve device:<request-id>; Worker approval uses the \
             Hub API",
        )),
        Target::Worker(id) => Ok(AuthCommand::ApproveWorker { id }),
        Target::Device(request_id) => Ok(AuthCommand::ApproveDevice { request_id, local }),
        other => Err(unsupported(
            "approve",
            &other,
            "worker:<id> or device:<request-id>",
        )),
    }
}

pub(super) fn deny(target: Target, local: bool) -> Result<AuthCommand, CliError> {
    match target {
        Target::Device(request_id) => Ok(AuthCommand::DenyDevice { request_id, local }),
        other => Err(unsupported("deny", &other, "device:<request-id>")),
    }
}

pub(super) fn rotate(target: Target, local: bool) -> Result<AuthCommand, CliError> {
    match target {
        Target::Worker(_) if local => Err(usage(
            "`--local` is only valid with rotate webtoken or rotate password; Worker rotation \
             uses the Hub API",
        )),
        Target::Worker(id) => Ok(AuthCommand::RotateWorker { id }),
        Target::WebToken => Ok(AuthCommand::RotateWebToken { local }),
        Target::Password if local => Ok(AuthCommand::RotateWebPassword),
        Target::Password => Err(require_local("rotate password")),
        other => Err(unsupported(
            "rotate",
            &other,
            "worker:<id>, webtoken, or password",
        )),
    }
}

/// `revoke <target>` or `revoke --all --local`; clap guarantees exactly one of the two.
pub(super) fn revoke(target: Option<Target>, local: bool) -> Result<AuthCommand, CliError> {
    match target {
        None if local => Ok(AuthCommand::RevokeAll),
        None => Err(require_local("revoke --all")),
        Some(Target::Worker(_)) if local => Err(usage(
            "`--local` is only valid with revoke credential:<id> or revoke --all; Worker \
             revocation uses the Hub API",
        )),
        Some(Target::Worker(id)) => Ok(AuthCommand::RevokeWorker { id }),
        Some(Target::Credential(credential_id)) => Ok(AuthCommand::RevokeCredential {
            credential_id,
            local,
        }),
        Some(other) => Err(unsupported(
            "revoke",
            &other,
            "worker:<id>, credential:<id>, or --all --local",
        )),
    }
}

/// Refuse the first given flag that does not apply to the selected target.
fn reject(form: &str, flags: &[(&str, bool)]) -> Result<(), CliError> {
    match flags.iter().find(|(_, given)| *given) {
        Some((flag, _)) => Err(usage(format!("{flag} does not apply to `{form}`"))),
        None => Ok(()),
    }
}

fn required<T>(value: Option<T>, form: &str, flag: &str) -> Result<T, CliError> {
    value.ok_or_else(|| usage(format!("`{form}` requires {flag}")))
}

fn unsupported(command: &str, target: &Target, accepted: &str) -> CliError {
    usage(format!(
        "`{command}` does not accept a {} target; expected {accepted}",
        target.label()
    ))
}

fn require_local(form: &str) -> CliError {
    usage(format!(
        "{form} is a Hub-local Root operation and requires --local; run it on the Hub host as \
         the OS administrator"
    ))
}
