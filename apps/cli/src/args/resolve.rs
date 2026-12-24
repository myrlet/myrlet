//! Translate the parsed grammar into an operation after cross-field validation.

use super::Target;
use super::{
    resource, task, usage, AnswerCommand, AuthCommand, ChatCommand, ChatListCommand,
    ChatPostCommand, ChatVerb, CheckTarget, CliError, Command, DownloadCommand, DownloadTarget,
    ExportCommand, ExportFormat, ImportWorker, ListCommand, LocalTarget, OwnerVerb, TaskKey,
    TasksCommand, Verb, WebhookVerb,
};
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
            Self::Mcp => Ok(Command::Mcp),
            Self::Version => Ok(Command::Version),
            Self::Doctor => Ok(Command::Doctor),
            Self::Completions { shell } => Ok(Command::Completions(shell)),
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
            Self::Show {
                target,
                round,
                grants,
                revisions,
                revision,
            } => resource::show(target, round, grants, revisions, revision).map(Command::Show),
            Self::Owner {
                command: OwnerVerb::Brief { inbox_cursor },
            } => Ok(Command::OwnerBrief { inbox_cursor }),
            Self::Download {
                task_id,
                artifact_id,
                archive,
                output,
            } => {
                let target = match (archive, artifact_id) {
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
                    task_id,
                    target,
                    output,
                }))
            }
            Self::Backup { output, local } => {
                if !local {
                    return Err(resource::require_local("backup"));
                }
                Ok(Command::Backup { output })
            }
            Self::Prune {
                older_than,
                dry_run,
                local,
            } => {
                if !local {
                    return Err(resource::require_local("prune"));
                }
                let older_than_ms = protocol::parse_positive_duration_ms(&older_than)
                    .map_err(|message| usage(format!("--older-than: {message}")))?;
                let older_than_ms =
                    i64::try_from(older_than_ms).map_err(|_| usage("--older-than is too large"))?;
                Ok(Command::Prune {
                    older_than_ms,
                    dry_run,
                })
            }
            Self::Restore {
                input,
                target,
                force,
                local,
            } => {
                if !local {
                    return Err(resource::require_local("restore"));
                }
                Ok(Command::Restore {
                    input,
                    target,
                    force,
                })
            }
            Self::Export {
                space,
                since,
                output,
                format,
            } => {
                if let Some(since) = since {
                    if since < 0 {
                        return Err(usage("--since must be a non-negative Unix-ms timestamp"));
                    }
                }
                let format = match format.as_deref() {
                    Some("jsonl") => ExportFormat::Jsonl,
                    Some("markdown") => ExportFormat::Markdown,
                    Some(_) => unreachable!("clap validates --format"),
                    None => {
                        let lower = output.to_ascii_lowercase();
                        if lower.ends_with(".md") || lower.ends_with(".markdown") {
                            ExportFormat::Markdown
                        } else {
                            ExportFormat::Jsonl
                        }
                    }
                };
                Ok(Command::Export(ExportCommand {
                    space_id: space,
                    since_ms: since,
                    output,
                    format,
                }))
            }
            Self::Create(args) => args.resolve().map(Command::Create),
            Self::Update(args) => args.resolve().map(Command::Update),
            Self::Answer {
                target,
                choice_id,
                text,
                idempotency_key,
            } => {
                let Target::Message(id) = target else {
                    return Err(usage("answer requires message:<id>"));
                };
                let request = match (choice_id, text) {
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
                    idempotency_key,
                }))
            }
            Self::Chat { command } => match command {
                ChatVerb::Post {
                    space,
                    from_task,
                    message,
                    intent,
                    choices,
                    idempotency_key,
                } => {
                    use protocol::{InboxChoice, InboxDecision};
                    let decision = match intent.as_deref().unwrap_or("notice") {
                        "notice" => {
                            if !choices.is_empty() {
                                return Err(usage("--choice requires --intent decision"));
                            }
                            None
                        }
                        "decision" => {
                            let mut parsed = Vec::with_capacity(choices.len());
                            for raw in choices {
                                let (id, label) = match raw.split_once('=') {
                                    Some((id, label))
                                        if !id.trim().is_empty() && !label.trim().is_empty() =>
                                    {
                                        (id, label)
                                    }
                                    _ => return Err(usage("--choice must use nonblank ID=LABEL")),
                                };
                                parsed.push(InboxChoice {
                                    id: id.to_owned(),
                                    label: label.to_owned(),
                                });
                            }
                            Some(InboxDecision { choices: parsed })
                        }
                        _ => unreachable!("clap validates --intent"),
                    };
                    Ok(Command::Chat(ChatCommand::Post(ChatPostCommand {
                        space_id: space,
                        request: protocol::CreateSpaceMessageRequest {
                            markdown: message,
                            from_task_id: from_task,
                            decision,
                        },
                        idempotency_key,
                    })))
                }
                ChatVerb::List {
                    space,
                    limit,
                    before,
                } => {
                    let before = before
                        .map(|raw| {
                            protocol::SpaceMessageCursor::decode(&raw).ok_or_else(|| {
                                usage("--before is not a Space Chat cursor this Hub issued")
                            })
                        })
                        .transpose()?;
                    Ok(Command::Chat(ChatCommand::List(ChatListCommand {
                        space_id: space,
                        limit,
                        before,
                    })))
                }
            },
            Self::Webhook { command } => match command {
                WebhookVerb::Test { id } => Ok(Command::WebhookTest { id }),
            },
            Self::Delete {
                target,
                idempotency_key,
            } => resource::delete(target, idempotency_key).map(Command::Delete),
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
                request_id,
                after_round,
                wait,
                timeout,
            } => match target {
                Target::Task(id) => task::control(
                    id,
                    request_id,
                    protocol::ControlOperation::Append,
                    Some(message),
                    after_round,
                    wait,
                    timeout,
                ),
                Target::Message(_) => Err(usage(
                    "Inbox content is immutable; append applies only to live Tasks",
                )),
                _ => Err(usage("append requires a bare Task ID")),
            },
            Self::Close {
                task_id,
                request_id,
            } => task::control(
                task_id,
                request_id,
                protocol::ControlOperation::Close,
                None,
                None,
                false,
                None,
            ),
            Self::Pause {
                task_id,
                request_id,
            } => task::control(
                task_id,
                request_id,
                protocol::ControlOperation::Interrupt,
                None,
                None,
                false,
                None,
            ),
            Self::Watch {
                task_ids,
                limit,
                until,
                space,
                round,
                after,
                after_event,
                epoch,
                timeout,
            } => {
                task::distinct(&task_ids)?;
                let inbox_wait = matches!(until.as_deref(), Some("inbox" | "any"));
                let attention_wait = until.as_deref() == Some("attention");
                if inbox_wait && !task_ids.is_empty() {
                    return Err(usage(
                        "--until inbox and --until any do not accept Task IDs",
                    ));
                }
                if attention_wait && !task_ids.is_empty() {
                    return Err(usage("--until attention does not accept Task IDs"));
                }
                if space.is_some() && !attention_wait {
                    return Err(usage("--space applies only to --until attention"));
                }
                if after.is_some() && !inbox_wait {
                    return Err(usage(
                        "--after applies only to --until inbox or --until any",
                    ));
                }
                if epoch.is_some() && after_event.is_none() {
                    return Err(usage("--epoch requires --after-event"));
                }
                if let Some(epoch) = &epoch {
                    if epoch.is_empty() || epoch.len() > 128 {
                        return Err(usage(
                            "--epoch must be the 1-128 character event stream epoch identifier",
                        ));
                    }
                }
                if after_event.is_some() {
                    let resume_wait =
                        matches!(until.as_deref(), Some("attention" | "settled" | "any"));
                    if !task_ids.is_empty() || round.is_some() || (!resume_wait && until.is_some())
                    {
                        return Err(usage(
                            "--after-event applies only to the global stream or --until attention, --until settled, or --until any",
                        ));
                    }
                }
                if task_ids.is_empty() && timeout.is_some() && until.is_none() && round.is_none() {
                    return Err(usage(
                        "--timeout requires a Task ID or an --until/--round wait condition",
                    ));
                }
                let inbox_after =
                    match after.as_deref() {
                        Some(raw) => Some(protocol::InboxCursor::decode(raw).ok_or_else(|| {
                            usage("--after is not an Inbox cursor this Hub issued")
                        })?),
                        None => None,
                    };
                Ok(Command::Watch {
                    limit,
                    targets: task_ids,
                    until_idle: until.as_deref() == Some("idle"),
                    until_settled: until.as_deref() == Some("settled"),
                    until_inbox: until.as_deref() == Some("inbox"),
                    until_any: until.as_deref() == Some("any"),
                    until_attention: attention_wait,
                    space,
                    inbox_after,
                    after_event,
                    epoch,
                    round,
                    timeout_seconds: timeout,
                })
            }
            Self::Stats {
                usage: include_usage,
                space,
                since,
            } => {
                if include_usage {
                    if let Some(raw) = &since {
                        protocol::parse_since(raw, protocol::now_ms())
                            .map_err(|message| usage(format!("--since: {message}")))?;
                    }
                }
                Ok(Command::Stats {
                    usage: include_usage,
                    space_id: space,
                    since,
                })
            }
            Self::Search {
                query,
                space,
                kind,
                limit,
            } => {
                let query = query.trim().to_owned();
                if query.is_empty() {
                    return Err(usage("search query must not be blank"));
                }
                if query.len() > protocol::MAX_SEARCH_QUERY_BYTES {
                    return Err(usage(format!(
                        "search query must be at most {} bytes",
                        protocol::MAX_SEARCH_QUERY_BYTES
                    )));
                }
                Ok(Command::Search {
                    query,
                    space_id: space,
                    kind,
                    limit,
                })
            }
            Self::Context(task) => local(LocalCommand::Context {
                task_id: TaskId::new(task.task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
            }),
            Self::Progress(task) => local(LocalCommand::Progress {
                task_id: TaskId::new(task.task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
            }),
            Self::Result {
                task_id,
                check,
                status,
            } => {
                let task_id = TaskId::new(task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?;
                local(match (check, status) {
                    (true, _) => LocalCommand::ResultCheck { task_id },
                    (_, true) => LocalCommand::ResultStatus { task_id },
                    _ => LocalCommand::ResultSync { task_id },
                })
            }
            Self::Attach { task_id, path } => local(LocalCommand::Attach {
                task_id: TaskId::new(task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
                path,
            }),
            Self::Detach {
                task_id,
                artifact_id,
            } => local(LocalCommand::Detach {
                task_id: TaskId::new(task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
                artifact_id,
            }),
            Self::Link {
                task_id,
                url,
                title,
            } => local(LocalCommand::Link {
                task_id: TaskId::new(task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
                url,
                title,
            }),
            Self::Unlink { task_id, link_id } => local(LocalCommand::Unlink {
                task_id: TaskId::new(task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
                link_id,
            }),
            Self::Done(task) => local(LocalCommand::Done {
                task_id: TaskId::new(task.task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
                close: task.close,
            }),
            Self::Claim {
                task_id,
                slot,
                capability,
                executor,
            } => {
                let task_id = task_id
                    .map(|raw| {
                        TaskId::new(raw)
                            .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))
                    })
                    .transpose()?;
                let slot_id = slot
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
                    capabilities: capability,
                    executor_kind: executor,
                })
            }
            Self::Finish { task_id } => Ok(Command::Finish {
                task_id: TaskId::new(task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
            }),
            Self::Fail {
                task_id,
                diagnostic,
            } => Ok(Command::Fail {
                task_id: TaskId::new(task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
                diagnostic,
            }),
            Self::Settle { task_id, idle } => {
                if !idle {
                    return Err(usage("settle requires --idle"));
                }
                Ok(Command::Settle {
                    task_id: TaskId::new(task_id)
                        .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
                    idle,
                })
            }
            Self::Login { credential_id } => auth(AuthCommand::Login { credential_id }),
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
            Self::Rotate(LocalTarget { target, local }) => {
                resource::rotate(target, local).map(Command::Auth)
            }
            Self::Revoke { target, local, .. } => {
                resource::revoke(target, local).map(Command::Auth)
            }
        }
    }
}
