//! Translate the parsed grammar into an operation after cross-field validation.

use super::{
    resource, task, usage, AuthCommand, CheckTarget, CliError, Command, DownloadCommand,
    ImportWorker, LocalTarget, TaskKey, TasksCommand, Verb,
};
use super::{Target, UpdateCommand};
use protocol::{LocalCommand, TaskId};

impl Verb {
    /// Apply the cross-field domain rules and select the operation.
    pub(super) fn resolve(self) -> Result<Command, CliError> {
        let tasks = Command::Tasks;
        let local =
            |command: LocalCommand| -> Result<Command, CliError> { Ok(Command::Local(command)) };
        let auth =
            |command: AuthCommand| -> Result<Command, CliError> { Ok(Command::Auth(command)) };
        match self {
            Self::List(list) => Ok(Command::List(list)),
            Self::Show {
                target,
                round,
                grants,
            } => resource::show(target, round, grants).map(Command::Show),
            Self::Download {
                task_id,
                artifact_id,
                output,
            } => Ok(Command::Download(DownloadCommand {
                task_id,
                artifact_id,
                output,
            })),
            Self::Create(args) => args.resolve().map(Command::Create),
            Self::Update(args) => args.resolve().map(Command::Update),
            Self::Delete { target } => resource::delete(target).map(Command::Delete),
            Self::Submit(args) => args.resolve().map(tasks),
            Self::Import {
                worker: Some(ImportWorker::Worker { file, stdin }),
                ..
            } => Ok(Command::ImportWorker { file, stdin }),
            Self::Import {
                file,
                idempotency_key,
                worker: None,
            } => Ok(tasks(TasksCommand::Import {
                file: file.ok_or_else(|| usage("import requires --file"))?,
                idempotency_key,
            })),
            Self::Check(CheckTarget::Config) => Ok(Command::CheckConfig),
            Self::Pair { hub_url, worker_id } => Ok(Command::Pair { hub_url, worker_id }),
            Self::Trigger(TaskKey {
                task_id: id,
                idempotency_key,
            }) => Ok(tasks(TasksCommand::Trigger {
                id,
                idempotency_key,
            })),
            Self::Cancel { key, reason } => Ok(tasks(TasksCommand::Cancel {
                id: key.task_id,
                idempotency_key: key.idempotency_key,
                reason,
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
            Self::Tree {
                task_id: id,
                direction,
                max_depth,
                limit,
            } => Ok(tasks(TasksCommand::Tree {
                id,
                direction,
                max_depth,
                limit,
            })),
            Self::Activity {
                task_id: id,
                after,
                limit,
            } => Ok(tasks(TasksCommand::Activity { id, after, limit })),
            Self::Rounds {
                task_id: id,
                after,
                limit,
            } => Ok(tasks(TasksCommand::Rounds { id, after, limit })),
            Self::Eligibility { task_id: id } => Ok(tasks(TasksCommand::Eligibility { id })),
            Self::Append {
                target,
                message,
                steer,
                request_id,
                idempotency_key,
                after_round,
                wait,
                timeout,
            } => match target {
                Target::Task(id) if idempotency_key.is_none() => task::control(
                    id,
                    request_id,
                    Some(message),
                    steer,
                    after_round,
                    wait,
                    timeout,
                ),
                Target::Task(_) => Err(usage("use --request-id for a live Task append")),
                Target::Message(id)
                    if !steer
                        && request_id.is_none()
                        && after_round.is_none()
                        && !wait
                        && timeout.is_none() =>
                {
                    Ok(Command::Update(UpdateCommand::Message {
                        id,
                        idempotency_key,
                        request: protocol::UpdateMessageRequest::Append(message),
                    }))
                }
                Target::Message(_) => Err(usage(
                    "--request-id, --steer, --after-round and --wait apply only to live Tasks",
                )),
                _ => Err(usage("append requires a bare Task ID or message:<id>")),
            },
            Self::Inputs { task_id, status } => Ok(Command::Inputs { task_id, status }),
            Self::ResolveInput {
                task_id,
                batch_id,
                resolution,
            } => Ok(Command::ResolveInput {
                task_id,
                batch_id,
                resolution,
            }),
            Self::Close {
                task_id,
                request_id,
            } => task::control(task_id, request_id, None, false, None, false, None),
            Self::Watch {
                task_ids,
                limit,
                until,
                round,
                timeout,
            } => {
                task::distinct(&task_ids)?;
                Ok(Command::Watch {
                    limit,
                    targets: task_ids,
                    until_idle: until.is_some(),
                    round,
                    timeout_seconds: timeout,
                })
            }
            Self::Stats => Ok(Command::Stats),
            Self::Context(task) => local(LocalCommand::Context {
                task_id: TaskId::new(task.task_id),
            }),
            Self::Progress(task) => local(LocalCommand::Progress {
                task_id: TaskId::new(task.task_id),
            }),
            Self::Result {
                task_id,
                check,
                status,
            } => {
                let task_id = TaskId::new(task_id);
                local(match (check, status) {
                    (true, _) => LocalCommand::ResultCheck { task_id },
                    (_, true) => LocalCommand::ResultStatus { task_id },
                    _ => LocalCommand::ResultSync { task_id },
                })
            }
            Self::Attach { task_id, path } => local(LocalCommand::Attach {
                task_id: TaskId::new(task_id),
                path,
            }),
            Self::Detach {
                task_id,
                artifact_id,
            } => local(LocalCommand::Detach {
                task_id: TaskId::new(task_id),
                artifact_id,
            }),
            Self::Link {
                task_id,
                url,
                title,
            } => local(LocalCommand::Link {
                task_id: TaskId::new(task_id),
                url,
                title,
            }),
            Self::Unlink { task_id, link_id } => local(LocalCommand::Unlink {
                task_id: TaskId::new(task_id),
                link_id,
            }),
            Self::Done(task) => local(LocalCommand::Done {
                task_id: TaskId::new(task.task_id),
            }),
            Self::Login => auth(AuthCommand::Login),
            Self::Logout => auth(AuthCommand::Logout),
            Self::Whoami => auth(AuthCommand::Whoami),
            Self::Enroll {
                ttl_seconds,
                suggested_worker_id,
            } => auth(AuthCommand::Enroll {
                ttl_seconds,
                suggested_worker_id,
            }),
            Self::Approve(LocalTarget { target, local }) => {
                resource::approve(target, local).map(Command::Auth)
            }
            Self::Deny(LocalTarget { target, local }) => {
                resource::deny(target, local).map(Command::Auth)
            }
            Self::Rotate(LocalTarget { target, local }) => {
                resource::rotate(target, local).map(Command::Auth)
            }
            Self::Revoke { target, local, .. } => {
                resource::revoke(target, local).map(Command::Auth)
            }
        }
    }
}
