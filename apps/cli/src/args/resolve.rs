//! Translate the parsed grammar into an operation after cross-field validation.

use super::locator::Target;
use super::verb::{
    ChatVerb, CheckTarget, ImportWorker, LocalTarget, McpVerb, OwnerVerb, TaskKey, WebhookVerb,
};
use super::{
    resource, task, usage, AnswerCommand, AuthCommand, ChatCommand, ChatListCommand,
    ChatPostCommand, CliError, Command, DownloadCommand, DownloadTarget, ExportCommand,
    ExportFormat, ListCommand, TasksCommand, Verb,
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
                command: OwnerVerb::Brief { inbox_cursor },
            } => Ok(Command::OwnerBrief { inbox_cursor }),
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
                let format = match args.format.as_deref() {
                    Some("jsonl") => ExportFormat::Jsonl,
                    Some("markdown") => ExportFormat::Markdown,
                    Some(_) => unreachable!("clap validates --format"),
                    None => {
                        let lower = args.output.to_ascii_lowercase();
                        if lower.ends_with(".md") || lower.ends_with(".markdown") {
                            ExportFormat::Markdown
                        } else {
                            ExportFormat::Jsonl
                        }
                    }
                };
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
            Self::Watch(args) => {
                let task_ids = args.task_ids;
                let limit = args.limit;
                let until = args.until;
                let space = args.space;
                let round = args.round;
                let after = args.after;
                let after_event = args.after_event;
                let epoch = args.epoch;
                let timeout = args.timeout;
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
                    if epoch.trim().is_empty()
                        || epoch.len() > 128
                        || epoch.chars().any(char::is_control)
                    {
                        return Err(usage(
                            "--epoch must be a nonblank 1-128 byte identifier without control characters",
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
                task_id: TaskId::new(task.task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
            }),
            Self::Progress(task) => local(LocalCommand::Progress {
                task_id: TaskId::new(task.task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
            }),
            Self::Result(args) => {
                let task_id = TaskId::new(args.task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?;
                local(match (args.check, args.status) {
                    (true, _) => LocalCommand::ResultCheck { task_id },
                    (_, true) => LocalCommand::ResultStatus { task_id },
                    _ => LocalCommand::ResultSync { task_id },
                })
            }
            Self::Attach(args) => local(LocalCommand::Attach {
                task_id: TaskId::new(args.task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
                path: args.path,
            }),
            Self::Detach(args) => local(LocalCommand::Detach {
                task_id: TaskId::new(args.task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
                artifact_id: args.artifact_id,
            }),
            Self::Link(args) => local(LocalCommand::Link {
                task_id: TaskId::new(args.task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
                url: args.url,
                title: args.title,
            }),
            Self::Unlink(args) => local(LocalCommand::Unlink {
                task_id: TaskId::new(args.task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
                link_id: args.link_id,
            }),
            Self::Done(task) => local(LocalCommand::Done {
                task_id: TaskId::new(task.task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
                close: task.close,
            }),
            Self::Claim(args) => {
                let task_id = args
                    .task_id
                    .map(|raw| {
                        TaskId::new(raw)
                            .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))
                    })
                    .transpose()?;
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
                task_id: TaskId::new(args.task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
            }),
            Self::Fail(args) => Ok(Command::Fail {
                task_id: TaskId::new(args.task_id)
                    .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
                diagnostic: args.diagnostic,
            }),
            Self::Settle(args) => {
                if !args.idle {
                    return Err(usage("settle requires --idle"));
                }
                Ok(Command::Settle {
                    task_id: TaskId::new(args.task_id)
                        .map_err(|_| usage("a Task ID must be 16 Crockford Base32 characters"))?,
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
