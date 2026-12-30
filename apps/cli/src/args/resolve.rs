//! Translate the parsed grammar into an operation after cross-field validation.

use super::locator::Target;
use super::verb::{
    CheckTarget, ImportWorker, LocalTarget, McpVerb, OwnerVerb, TaskKey, WebhookVerb,
};
use super::{
    resource, task, usage, AnswerCommand, AuthCommand, CliError, Command, DownloadCommand,
    DownloadTarget, ExportCommand, ExportFormat, ListCommand, TasksCommand, Verb,
};
use protocol::{LocalCommand, TaskId};

mod chat;
mod watch;

impl Verb {
    /// Apply the cross-field domain rules and select the operation.
    pub(super) fn resolve(self) -> Result<Command, CliError> {
        let tasks = Command::Tasks;
        let local =
            |command: LocalCommand| -> Result<Command, CliError> { Ok(Command::Local(command)) };
        let auth =
            |command: AuthCommand| -> Result<Command, CliError> { Ok(Command::Auth(command)) };
        match self {
            Self::Mcp { command } => match command {
                None => Ok(Command::Mcp),
                Some(McpVerb::Config { client }) => Ok(Command::McpConfig { client }),
            },
            Self::Version => Ok(Command::Version),
            Self::Doctor => Ok(Command::Doctor),
            Self::Completions(args) => Ok(Command::Completions(args.shell)),
            Self::List(list) => {
                if let ListCommand::Messages {
                    summary: false,
                    limit: Some(limit),
                    ..
                } = &list
                {
                    if *limit > 50 {
                        return Err(usage("list messages --limit must be at most 50"));
                    }
                }
                Ok(Command::List(list))
            }
            Self::Show(args) => resource::show(
                args.target,
                args.round,
                args.grants,
                args.revisions,
                args.revision,
            )
            .map(Command::Show),
            Self::Owner {
                command:
                    OwnerVerb::Brief {
                        inbox_cursor,
                        mentions_cursor,
                    },
            } => Ok(Command::OwnerBrief {
                inbox_cursor,
                mentions_cursor,
            }),
            Self::Download(args) => {
                let target = match (args.archive, args.artifact_id) {
                    (true, None) => DownloadTarget::Archive,
                    (false, Some(artifact_id)) => DownloadTarget::Artifact(artifact_id),
                    (true, Some(_)) => {
                        return Err(usage("--archive conflicts with <artifact-id>"));
                    }
                    (false, None) => {
                        return Err(usage("download requires an Artifact ID or --archive"));
                    }
                };
                Ok(Command::Download(DownloadCommand {
                    task_id: args.task_id,
                    target,
                    output: args.output,
                }))
            }
            Self::Backup(args) => {
                if !args.local {
                    return Err(resource::require_local("backup"));
                }
                Ok(Command::Backup {
                    output: args.output,
                })
            }
            Self::Prune(args) => {
                if !args.local {
                    return Err(resource::require_local("prune"));
                }
                let older_than_ms = protocol::parse_positive_duration_ms(&args.older_than)
                    .map_err(|message| usage(format!("--older-than: {message}")))?;
                let older_than_ms =
                    i64::try_from(older_than_ms).map_err(|_| usage("--older-than is too large"))?;
                Ok(Command::Prune {
                    older_than_ms,
                    dry_run: args.dry_run,
                })
            }
            Self::Restore(args) => {
                if !args.local {
                    return Err(resource::require_local("restore"));
                }
                Ok(Command::Restore {
                    input: args.input,
                    target: args.target,
                    force: args.force,
                })
            }
            Self::Export(args) => {
                if let Some(since) = args.since {
                    if since < 0 {
                        return Err(usage("--since must be a non-negative Unix-ms timestamp"));
                    }
                }
                let format = export_format(args.format.as_deref(), &args.output)?;
                Ok(Command::Export(ExportCommand {
                    space_id: args.space,
                    since_ms: args.since,
                    output: args.output,
                    format,
                }))
            }
            Self::Create(args) => args.resolve().map(Command::Create),
            Self::Update(args) => args.resolve().map(Command::Update),
            Self::Answer(args) => {
                let Target::Message(id) = args.target else {
                    return Err(usage("answer requires message:<id>"));
                };
                let request = match (args.choice_id, args.text) {
                    (Some(choice_id), None) => protocol::AnswerMessageRequest {
                        choice_id: Some(choice_id),
                        text: None,
                    },
                    (None, Some(text)) => protocol::AnswerMessageRequest {
                        choice_id: None,
                        text: Some(text),
                    },
                    _ => {
                        return Err(usage(
                            "answer requires exactly one of --choice-id or --text",
                        ))
                    }
                };
                Ok(Command::Answer(AnswerCommand {
                    id,
                    request,
                    idempotency_key: args.idempotency_key,
                }))
            }
            Self::Chat { command } => chat::resolve(command),
            Self::Webhook { command } => match command {
                WebhookVerb::Test { id } => Ok(Command::WebhookTest { id }),
            },
            Self::Delete(args) => {
                resource::delete(args.target, args.idempotency_key).map(Command::Delete)
            }
            Self::Submit(args) => args.resolve().map(tasks),
            Self::Import {
                worker: Some(ImportWorker::Worker { file, stdin }),
                ..
            } => Ok(Command::ImportWorker { file, stdin }),
            Self::Import {
                file,
                variables,
                dry_run,
                idempotency_key,
                worker: None,
            } => {
                let variables =
                    crate::template::parse_assignments(variables.iter().map(String::as_str))
                        .map_err(usage)?;
                Ok(tasks(TasksCommand::Import {
                    file: file.ok_or_else(|| usage("import requires --file"))?,
                    variables,
                    dry_run,
                    idempotency_key,
                }))
            }
            Self::Check(CheckTarget::Config) => Ok(Command::CheckConfig),
            Self::Pair(args) => Ok(Command::Pair {
                hub_url: args.hub_url,
                worker_id: args.worker_id,
            }),
            Self::Trigger(TaskKey {
                task_id: id,
                idempotency_key,
            }) => Ok(tasks(TasksCommand::Trigger {
                id,
                idempotency_key,
            })),
            Self::Cancel(args) => Ok(tasks(TasksCommand::Cancel {
                id: args.key.task_id,
                idempotency_key: args.key.idempotency_key,
                reason: args.reason,
            })),
            Self::Retry(TaskKey {
                task_id: id,
                idempotency_key,
            }) => Ok(tasks(TasksCommand::Retry {
                id,
                idempotency_key,
            })),
            Self::Take(TaskKey {
                task_id: id,
                idempotency_key,
            }) => Ok(tasks(TasksCommand::Take {
                id,
                idempotency_key,
            })),
            Self::Tree(args) => Ok(tasks(TasksCommand::Tree {
                id: args.task_id,
                direction: args.direction,
                max_depth: args.max_depth,
                limit: args.limit,
            })),
            Self::Activity(args) => Ok(tasks(TasksCommand::Activity {
                id: args.task_id,
                after: args.after,
                limit: args.limit,
            })),
            Self::Rounds(args) => Ok(tasks(TasksCommand::Rounds {
                id: args.task_id,
                after: args.after,
                limit: args.limit,
            })),
            Self::Eligibility(args) => Ok(tasks(TasksCommand::Eligibility { id: args.task_id })),
            Self::Append(args) => match args.target {
                Target::Task(id) => task::control(
                    id,
                    args.request_id,
                    protocol::ControlOperation::Append,
                    Some(args.message),
                    args.after_round,
                    args.wait,
                    args.timeout,
                ),
                Target::Message(_) => Err(usage(
                    "Inbox content is immutable; append applies only to live Tasks",
                )),
                _ => Err(usage("append requires a bare Task ID")),
            },
            Self::Close(args) => task::control(
                args.task_id,
                args.request_id,
                protocol::ControlOperation::Close,
                None,
                None,
                false,
                None,
            ),
            Self::Pause(args) => task::control(
                args.task_id,
                args.request_id,
                protocol::ControlOperation::Interrupt,
                None,
                None,
                false,
                None,
            ),
            Self::Watch(args) => watch::resolve(args),
            Self::Brief { space, owner } => Ok(Command::Brief {
                space_id: space,
                owner,
            }),
            Self::Stats(args) => {
                if args.usage {
                    if let Some(raw) = &args.since {
                        protocol::parse_since(raw, protocol::now_ms())
                            .map_err(|message| usage(format!("--since: {message}")))?;
                    }
                }
                Ok(Command::Stats {
                    usage: args.usage,
                    space_id: args.space,
                    since: args.since,
                })
            }
            Self::Context(task) => local(LocalCommand::Context {
                task_id: task_id(task.task_id)?,
            }),
            Self::Progress(task) => local(LocalCommand::Progress {
                task_id: task_id(task.task_id)?,
            }),
            Self::Result(args) => {
                let task_id = task_id(args.task_id)?;
                local(match (args.check, args.status) {
                    (true, _) => LocalCommand::ResultCheck { task_id },
                    (_, true) => LocalCommand::ResultStatus { task_id },
                    _ => LocalCommand::ResultSync { task_id },
                })
            }
            Self::Attach(args) => local(LocalCommand::Attach {
                task_id: task_id(args.task_id)?,
                path: args.path,
            }),
            Self::Detach(args) => local(LocalCommand::Detach {
                task_id: task_id(args.task_id)?,
                artifact_id: args.artifact_id,
            }),
            Self::Link(args) => local(LocalCommand::Link {
                task_id: task_id(args.task_id)?,
                url: args.url,
                title: args.title,
            }),
            Self::Unlink(args) => local(LocalCommand::Unlink {
                task_id: task_id(args.task_id)?,
                link_id: args.link_id,
            }),
            Self::Done(task) => local(LocalCommand::Done {
                task_id: task_id(task.task_id)?,
                close: task.close,
            }),
            Self::Claim(args) => {
                let task_id = args.task_id.map(task_id).transpose()?;
                let slot_id = args
                    .slot
                    .map(|raw| {
                        let id = protocol::SlotId::new(raw);
                        if id.index().is_some() {
                            Ok(id)
                        } else {
                            Err(usage("--slot must be slot-1 through slot-256"))
                        }
                    })
                    .transpose()?;
                Ok(Command::Claim {
                    task_id,
                    slot_id,
                    capabilities: args.capability,
                    executor_kind: args.executor,
                })
            }
            Self::Finish(args) => Ok(Command::Finish {
                task_id: task_id(args.task_id)?,
            }),
            Self::Fail(args) => Ok(Command::Fail {
                task_id: task_id(args.task_id)?,
                diagnostic: args.diagnostic,
            }),
            Self::Settle(args) => {
                if !args.idle {
                    return Err(usage("settle requires --idle"));
                }
                Ok(Command::Settle {
                    task_id: task_id(args.task_id)?,
                    idle: args.idle,
                })
            }
            Self::Login(args) => auth(AuthCommand::Login {
                hub_url: args.hub_url,
                credential_id: args.credential_id,
            }),
            Self::Logout => auth(AuthCommand::Logout),
            Self::Whoami => auth(AuthCommand::Whoami),
            Self::Enroll(args) => auth(AuthCommand::Enroll {
                ttl_seconds: args.ttl_seconds,
                suggested_worker_id: args.suggested_worker_id,
                auto_approve: args.auto_approve,
            }),
            Self::Approve(LocalTarget { target, local }) => {
                resource::approve(target, local).map(Command::Auth)
            }
            Self::Rotate(LocalTarget { target, local }) => {
                resource::rotate(target, local).map(Command::Auth)
            }
            Self::Revoke(args) => resource::revoke(args.target, args.local).map(Command::Auth),
        }
    }
}

fn task_id(raw: String) -> Result<TaskId, CliError> {
    TaskId::new(raw).map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))
}

fn export_format(format: Option<&str>, output: &str) -> Result<ExportFormat, CliError> {
    match format {
        Some("jsonl") => Ok(ExportFormat::Jsonl),
        Some("markdown") => Ok(ExportFormat::Markdown),
        Some(other) => Err(usage(format!(
            "--format must be jsonl or markdown, got {other:?}"
        ))),
        None if has_markdown_extension(output) => Ok(ExportFormat::Markdown),
        None => Ok(ExportFormat::Jsonl),
    }
}

/// Match the output path's `.md` / `.markdown` suffix without allocating a lowercase copy.
fn has_markdown_extension(output: &str) -> bool {
    let bytes = output.as_bytes();
    let ends_with = |suffix: &[u8]| {
        bytes.len() >= suffix.len()
            && bytes[bytes.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
    };
    ends_with(b".md") || ends_with(b".markdown")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_format_matches_extension_case_insensitively() {
        assert_eq!(
            export_format(None, "report.MD").unwrap(),
            ExportFormat::Markdown
        );
        assert_eq!(
            export_format(None, "exports/MarkDown").unwrap(),
            ExportFormat::Jsonl
        );
        assert_eq!(
            export_format(None, "a/b.MarkDown").unwrap(),
            ExportFormat::Markdown
        );
        assert_eq!(
            export_format(None, "report.jsonl").unwrap(),
            ExportFormat::Jsonl
        );
        assert_eq!(
            export_format(None, "a.md.txt").unwrap(),
            ExportFormat::Jsonl
        );
        assert_eq!(
            export_format(Some("jsonl"), "report.md").unwrap(),
            ExportFormat::Jsonl
        );
    }

    #[test]
    fn invalid_explicit_export_format_is_a_usage_error() {
        let Err(CliError::Usage(message)) = export_format(Some("html"), "report.md") else {
            panic!("expected a usage error");
        };
        assert!(message.contains("--format"), "{message}");
    }
}
