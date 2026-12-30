//! `update <target>` args and shared applicability checks over typed locators.

use clap::builder::BoolishValueParser;
use clap::Args;
use protocol::{PermissionTier, SpaceAccessLevel};

use super::super::locator::{tokens, worker_id, Target};
use super::super::task::TaskEdit;
use super::super::{read_json_file, usage, UpdateCommand};
use super::helpers::{reject, required, unsupported};
use crate::CliError;

mod role;
mod settings;
mod space;
mod webhook;
mod worker_config;

use settings::RuntimeSettingsUpdateArgs;
use webhook::WebhookUpdateArgs;
use worker_config::WorkerConfigUpdateArgs;

/// `update <target>`; each target accepts only its own flags.
#[derive(Args)]
pub(crate) struct UpdateArgs {
    /// <task-id>, message:<id>, worker:<id>, worker-config, space:<id>, role:<name>, doc:<id>, webhook:<id>, prompt:<id>, schedule:<id>, policy, or settings
    #[arg(value_parser = Target::parse)]
    target: Target,
    #[command(flatten, next_help_heading = "Task")]
    task: TaskEdit,
    /// Mark the shared message read (Admin only)
    #[arg(long, help_heading = "Message", conflicts_with_all = ["unread", "withdraw"])]
    read: bool,
    /// Mark the shared message unread (Admin only)
    #[arg(long, help_heading = "Message", conflicts_with = "withdraw")]
    unread: bool,
    /// Withdraw the sending Worker's own unanswered decision request
    #[arg(long, help_heading = "Message", conflicts_with_all = ["read", "unread"])]
    withdraw: bool,
    /// Reuse when retrying a Task, Schedule or message edit; generated if omitted
    #[arg(long)]
    idempotency_key: Option<String>,
    /// Task: JSON object of fields to change; prompt or document: UTF-8 Markdown file; role: full replacement JSON
    #[arg(long, value_name = "PATH")]
    file: Option<String>,
    /// Document: current revision required for an optimistic-lock write (0 on first write)
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64))]
    expected_revision: Option<u64>,
    /// Role: optional human-readable description
    #[arg(long)]
    description: Option<String>,
    /// Role: referenced Named Prompt key
    #[arg(long, value_name = "KEY")]
    prompt_key: Option<String>,
    /// Role: default tag (repeatable)
    #[arg(long = "tag")]
    tags: Vec<String>,
    /// Role: soft model preference passed verbatim to the Harness, not a claim constraint
    #[arg(long, value_name = "MODEL")]
    preferred_model: Option<String>,
    /// Role: whole execution limit in seconds, including idle time
    #[arg(long, value_name = "N")]
    timeout_seconds: Option<u64>,
    /// Worker, Space or Schedule name
    #[arg(long)]
    name: Option<String>,
    /// Worker authority: worker for scoped access or owner for global coordination
    #[arg(long, value_name = "TIER", value_parser = tokens(&["worker", "owner"], PermissionTier::parse), help_heading = "Worker")]
    permission_tier: Option<PermissionTier>,
    /// Stop assigning new Tasks to this Worker while existing Tasks finish
    #[arg(long, value_name = "BOOL", value_parser = BoolishValueParser::new(), help_heading = "Worker")]
    draining: Option<bool>,
    /// Enable or disable automatic Worker approval
    #[arg(long, value_name = "BOOL", value_parser = BoolishValueParser::new(), help_heading = "Policy")]
    auto_approve: Option<bool>,
    /// Grant this Worker explicit access to space:<id> (Admin)
    #[arg(long, value_name = "WORKER_ID", value_parser = worker_id, help_heading = "Space")]
    grant_worker: Option<String>,
    /// read allows Space reads; collaborate also allows Chat and live Task control
    #[arg(long, value_name = "LEVEL", value_parser = tokens(
        &["read", "collaborate"],
        SpaceAccessLevel::parse,
    ), help_heading = "Space")]
    access: Option<SpaceAccessLevel>,
    /// Revoke this Worker's explicit access to space:<id> (Admin)
    #[arg(long, value_name = "WORKER_ID", value_parser = worker_id, help_heading = "Space")]
    revoke_worker: Option<String>,
    /// Schedule: definition template JSON file
    #[arg(long, value_name = "PATH", help_heading = "Schedule")]
    schedule_file: Option<String>,
    /// Schedule: next trigger instant in UTC Unix milliseconds
    #[arg(long, help_heading = "Schedule", value_parser = clap::value_parser!(i64).range(0..))]
    next_trigger_at_ms: Option<i64>,
    /// Schedule: clear the next trigger instant
    #[arg(long, help_heading = "Schedule", conflicts_with = "next_trigger_at_ms")]
    clear_next_trigger: bool,
    /// Schedule: fixed repeat interval in whole seconds
    #[arg(long, help_heading = "Schedule", value_parser = clap::value_parser!(i64).range(1..))]
    repeat_every_seconds: Option<i64>,
    /// Schedule: clear the repeat interval
    #[arg(
        long,
        help_heading = "Schedule",
        conflicts_with = "repeat_every_seconds"
    )]
    clear_interval: bool,
    /// Schedule: enable or disable the Schedule
    #[arg(long, help_heading = "Schedule", value_name = "BOOL", value_parser = BoolishValueParser::new())]
    schedule_enabled: Option<bool>,
    #[command(flatten)]
    settings: RuntimeSettingsUpdateArgs,
    #[command(flatten)]
    webhook: WebhookUpdateArgs,
    #[command(flatten)]
    worker_config: WorkerConfigUpdateArgs,
}

impl UpdateArgs {
    pub(crate) fn resolve(self) -> Result<UpdateCommand, CliError> {
        let task = self.task.given();
        let key = ("--idempotency-key", self.idempotency_key.is_some());
        let file = ("--file", self.file.is_some());
        let name = ("--name", self.name.is_some());
        let tier = ("--permission-tier", self.permission_tier.is_some());
        let draining = ("--draining", self.draining.is_some());
        let auto_approve = ("--auto-approve", self.auto_approve.is_some());
        let grant_worker = ("--grant-worker", self.grant_worker.is_some());
        let access = ("--access", self.access.is_some());
        let revoke_worker = ("--revoke-worker", self.revoke_worker.is_some());
        let expected_revision = ("--expected-revision", self.expected_revision.is_some());
        let schedule_flag = (
            "--next-trigger-at-ms",
            self.schedule_file.is_some()
                || self.next_trigger_at_ms.is_some()
                || self.clear_next_trigger
                || self.repeat_every_seconds.is_some()
                || self.clear_interval
                || self.schedule_enabled.is_some(),
        );
        let settings_flags = settings::flags(&self.settings);
        let worker_config_flags = worker_config::flags(&self.worker_config);
        // The first rejected flag is observable, so all update forms share this order.
        let common_flags = [
            key,
            file,
            expected_revision,
            name,
            tier,
            draining,
            auto_approve,
            grant_worker,
            access,
            revoke_worker,
        ];
        let (form, allowed): (&str, &[(&str, bool)]) = match &self.target {
            Target::Message(_) => ("update message:<id>", &[key]),
            Target::Task(_) => ("update <task-id>", &[key, file]),
            Target::Worker(_) => ("update worker:<id>", &[name, tier, draining]),
            Target::Space(_) => (
                "update space:<id>",
                &[name, grant_worker, access, revoke_worker],
            ),
            Target::Prompt(_) => ("update prompt:<id>", &[file]),
            Target::Document(_) => ("update doc:<id>", &[file, expected_revision]),
            Target::Policy => ("update policy", &[auto_approve]),
            Target::Settings => ("update settings", &[]),
            Target::Schedule(_) => ("update schedule:<id>", &[key, name]),
            Target::Role(_) => ("update role:<name>", &[file]),
            Target::Webhook(_) => ("update webhook:<id>", &[]),
            Target::WorkerConfig => ("update worker-config", &[]),
            other => return Err(unsupported(
                "update",
                other,
                "<task-id>, message:<id>, worker:<id>, space:<id>, prompt:<id>, role:<name>, doc:<id>, schedule:<id>, webhook:<id>, policy, settings, or worker-config",
            )),
        };
        if matches!(self.target, Target::WorkerConfig) {
            if let Some((flag, _)) = task
                .iter()
                .find(|(flag, given)| *given && *flag != "--capability")
            {
                return Err(usage(format!("{flag} does not apply to `{form}`")));
            }
        } else if !matches!(self.target, Target::Task(_) | Target::Role(_)) {
            if matches!(self.target, Target::Webhook(_)) {
                let denied: Vec<_> = task
                    .iter()
                    .copied()
                    .filter(|(flag, _)| *flag != "--space")
                    .collect();
                reject(form, &denied)?;
            } else {
                reject(form, &task)?;
            }
        }
        if !matches!(self.target, Target::WorkerConfig) {
            reject(form, &worker_config_flags)?;
        }
        if !matches!(self.target, Target::Role(_)) {
            reject(
                form,
                &[
                    ("--description", self.description.is_some()),
                    ("--prompt-key", self.prompt_key.is_some()),
                    ("--tag", !self.tags.is_empty()),
                    ("--preferred-model", self.preferred_model.is_some()),
                    ("--timeout-seconds", self.timeout_seconds.is_some()),
                ],
            )?;
        }
        if !matches!(self.target, Target::Schedule(_)) {
            reject(form, &[schedule_flag])?;
        }
        if !matches!(self.target, Target::Message(_)) {
            reject(
                form,
                &[
                    ("--read", self.read),
                    ("--unread", self.unread),
                    ("--withdraw", self.withdraw),
                ],
            )?;
        }
        let inapplicable: Vec<_> = common_flags
            .into_iter()
            .filter(|flag| !allowed.contains(flag))
            .collect();
        reject(form, &inapplicable)?;
        if !matches!(self.target, Target::Settings) {
            reject(form, &settings_flags)?;
        }
        if !matches!(self.target, Target::Webhook(_)) {
            webhook::reject_non_webhook_flags(form, &self.webhook)?;
        }
        Ok(match self.target.clone() {
            Target::Message(id) => {
                let request = if self.withdraw {
                    protocol::UpdateMessageRequest::Withdraw(true)
                } else if self.read || self.unread {
                    protocol::UpdateMessageRequest::Read(self.read)
                } else {
                    return Err(usage(
                        "update message:<id> requires --read, --unread, or --withdraw",
                    ));
                };
                UpdateCommand::Message {
                    id,
                    idempotency_key: self.idempotency_key,
                    request,
                }
            }
            Target::Schedule(id) => {
                let definition = self
                    .schedule_file
                    .as_deref()
                    .map(read_json_file)
                    .transpose()?;
                let next_trigger_at_ms = if self.clear_next_trigger {
                    Some(None)
                } else {
                    self.next_trigger_at_ms.map(Some)
                };
                let repeat_every_seconds = if self.clear_interval {
                    Some(None)
                } else {
                    self.repeat_every_seconds.map(Some)
                };
                if !name.1
                    && definition.is_none()
                    && next_trigger_at_ms.is_none()
                    && repeat_every_seconds.is_none()
                    && self.schedule_enabled.is_none()
                {
                    return Err(usage(
                        "update schedule:<id> requires --name, --schedule-file, --next-trigger-at-ms, --repeat-every-seconds, or --schedule-enabled",
                    ));
                }
                UpdateCommand::Schedule {
                    id,
                    idempotency_key: self.idempotency_key,
                    request: Box::new(protocol::UpdateScheduleRequest {
                        name: self.name,
                        definition,
                        next_trigger_at_ms,
                        repeat_every_seconds,
                        enabled: self.schedule_enabled,
                    }),
                }
            }
            Target::Task(id) => self.task.into_update(id, self.idempotency_key, self.file)?,
            Target::Worker(id) => {
                if !(name.1 || tier.1 || draining.1) {
                    return Err(usage(
                        "update worker requires --permission-tier, --name, and/or --draining",
                    ));
                }
                UpdateCommand::Worker {
                    id,
                    permission_tier: self.permission_tier,
                    name: self.name,
                    draining: self.draining,
                }
            }
            Target::Space(id) => self.resolve_space(id)?,
            Target::Role(id) => self.resolve_role(id)?,
            Target::Webhook(id) => self.resolve_webhook(id)?,
            Target::Prompt(id) => UpdateCommand::Prompt {
                id,
                file: required(self.file, form, "--file")?,
            },
            Target::Document(id) => UpdateCommand::Document {
                id,
                file: required(self.file, form, "--file")?,
                expected_revision: required(
                    self.expected_revision,
                    form,
                    "--expected-revision <n>",
                )?,
            },
            Target::Settings => self.resolve_settings()?,
            Target::WorkerConfig => self.resolve_worker_config()?,
            _ => UpdateCommand::Policy {
                auto_approve: required(self.auto_approve, form, "--auto-approve")?,
            },
        })
    }
}
