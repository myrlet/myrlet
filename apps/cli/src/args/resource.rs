//! Typed-locator verbs: `show`, `create`, `update`, `delete`, `approve`, `deny`, `rotate`,
//! and `revoke`.
//!
//! clap parses each verb's flags; this module selects the operation from the locator kind
//! and refuses a flag that does not apply to that kind.

use clap::builder::BoolishValueParser;
use clap::Args;
use protocol::{
    ApiCredentialTier, CompletionPolicy, ExecutorKind, InboxChoice, InboxDecision, McpMode,
    PermissionTier, PutRoleRequest, RuntimeSettingUpdate, SpaceAccessLevel, SpaceId, TaskExecution,
    TaskPriority, TaskRouting, WorkerId, MAX_ADMIN_CREDENTIAL_LABEL_BYTES, MAX_WORKER_CAPABILITIES,
};

use super::locator::{
    canonical_space, canonical_task, canonical_worker, capability_name, create_target,
    executor_name, tokens, worker_id, Target,
};
use super::task::TaskEdit;
use super::{
    read_json_file, usage, AuthCommand, CreateCommand, DeleteCommand, ShowCommand, UpdateCommand,
    WorkerConfigExecutor, WorkerConfigExecutorModels, WorkerConfigUpdate,
};
use crate::CliError;

const ROLE_EXECUTOR_KINDS: &[&str] = &["claude", "codex", "pi", "acp", "process"];
const ROLE_COMPLETION_POLICIES: &[&str] = &["auto", "manual"];

pub(super) fn show(
    target: Target,
    round: Option<u32>,
    grants: bool,
    revisions: bool,
    revision: Option<u64>,
) -> Result<ShowCommand, CliError> {
    if !matches!(target, Target::Document(_)) {
        if revisions {
            return Err(usage("--revisions applies only when showing a doc:<id>"));
        }
        if revision.is_some() {
            return Err(usage("--revision applies only when showing a doc:<id>"));
        }
    }
    Ok(match (target, round) {
        (Target::Task(id), Some(number)) if !grants => ShowCommand::Round { id, number },
        (Target::Task(id), None) if !grants => ShowCommand::Task { id },
        (_, Some(_)) => return Err(usage("--round applies only when showing a Task")),
        (Target::Message(id), None) if !grants => ShowCommand::Message { id },
        (Target::Worker(id), None) if !grants => ShowCommand::Worker { id },
        (Target::Space(id), None) if grants => ShowCommand::SpaceGrants { id },
        (Target::Space(id), None) => ShowCommand::Space { id },
        (Target::Prompt(id), None) if !grants => ShowCommand::Prompt { id },
        (Target::Document(id), None) if !grants => ShowCommand::Document {
            id,
            revisions,
            revision,
        },
        (Target::Role(name), None) if !grants => ShowCommand::Role { name },
        (Target::Schedule(id), None) if !grants => ShowCommand::Schedule { id },
        (Target::Webhook(id), None) if !grants => ShowCommand::Webhook { id },
        (Target::Policy, None) if !grants => ShowCommand::Policy,
        (Target::Settings, None) if !grants => ShowCommand::Settings,
        (Target::WorkerConfig, None) if !grants => ShowCommand::WorkerConfig,
        (_, None) if grants => return Err(usage("--grants applies only to space:<id>")),
        (other, None) => {
            return Err(unsupported(
                "show",
                &other,
                "<task-id>, message:<id>, worker:<id>, space:<id>, prompt:<id>, role:<name>, doc:<id>, schedule:<id>, webhook:<id>, policy, settings, or worker-config",
            ))
        }
    })
}

pub(super) fn delete(
    target: Target,
    idempotency_key: Option<String>,
) -> Result<DeleteCommand, CliError> {
    if idempotency_key.is_some() && !matches!(&target, Target::Schedule(_)) {
        return Err(usage(
            "--idempotency-key applies only to `delete schedule:<id>`",
        ));
    }
    Ok(match target {
        Target::Space(id) => DeleteCommand::Space { id },
        Target::Prompt(id) => DeleteCommand::Prompt { id },
        Target::Role(name) => DeleteCommand::Role { name },
        Target::Capability(name) => DeleteCommand::Capability { name },
        Target::Schedule(id) => DeleteCommand::Schedule {
            id,
            idempotency_key,
        },
        Target::Webhook(id) => DeleteCommand::Webhook { id },
        Target::EventSubscription(id) => DeleteCommand::EventSubscription { id },
        other => {
            return Err(unsupported(
                "delete",
                &other,
                "space:<id>, prompt:<id>, role:<name>, capability:<name>, schedule:<id>, webhook:<id>, or event-subscription:<id>",
            ))
        }
    })
}

/// `create <target>`; each target accepts only its own flags.
#[derive(Args)]
pub(super) struct CreateArgs {
    /// task, message, space:<id>, capability:<name>, schedule, credential, webtoken, or password
    #[arg(value_parser = create_target)]
    target: Target,
    /// Draft Task title (required for task)
    #[arg(long, allow_hyphen_values = true, help_heading = "Task")]
    title: Option<String>,
    #[arg(long, allow_hyphen_values = true, help_heading = "Task")]
    prompt: Option<String>,
    /// Space ID (default general; Role default space)
    #[arg(long, value_name = "ID", value_parser = canonical_space, help_heading = "Task")]
    space: Option<SpaceId>,
    /// Claim priority: high, normal (default), or low (draft Task or Role default)
    #[arg(long, value_name = "PRIORITY", value_parser = tokens(&["high", "normal", "low"], TaskPriority::parse), help_heading = "Task")]
    priority: Option<TaskPriority>,
    /// Role: referenced Named Prompt key
    #[arg(long, value_name = "KEY")]
    prompt_key: Option<String>,
    /// Role: default tag (repeatable)
    #[arg(long = "tag")]
    tags: Vec<String>,
    /// Role: required capability (repeatable)
    #[arg(long = "capability", value_name = "NAME", value_parser = capability_name)]
    capabilities: Vec<String>,
    /// Role: soft Worker preference
    #[arg(long, value_name = "WORKER_ID", value_parser = canonical_worker)]
    preferred_worker_id: Option<WorkerId>,
    /// Role: soft Executor preference
    #[arg(long, value_name = "KIND", value_parser = tokens(ROLE_EXECUTOR_KINDS, ExecutorKind::parse))]
    preferred_executor_kind: Option<ExecutorKind>,
    /// Role: soft named ACP Executor instance preference
    #[arg(long, value_name = "NAME", value_parser = executor_name)]
    preferred_executor_name: Option<String>,
    /// Role: native model passed verbatim
    #[arg(long, value_name = "MODEL")]
    preferred_model: Option<String>,
    /// Role: execution timeout in seconds
    #[arg(long, value_name = "N")]
    timeout_seconds: Option<u64>,
    /// Role: completion policy
    #[arg(long, value_name = "POLICY", value_parser = tokens(ROLE_COMPLETION_POLICIES, CompletionPolicy::parse))]
    completion_policy: Option<CompletionPolicy>,
    /// Name of the Space or standalone Schedule (required)
    #[arg(long)]
    name: Option<String>,
    /// Schedule definition JSON file (required for schedule)
    #[arg(long, value_name = "PATH", help_heading = "Schedule")]
    file: Option<String>,
    /// First trigger instant in UTC Unix milliseconds (required for schedule)
    #[arg(long, help_heading = "Schedule", value_parser = clap::value_parser!(i64).range(0..))]
    next_trigger_at_ms: Option<i64>,
    /// Optional fixed repeat interval in whole seconds (schedule only)
    #[arg(long, help_heading = "Schedule", value_parser = clap::value_parser!(i64).range(1..))]
    repeat_every_seconds: Option<i64>,
    /// Create the Schedule or webhook disabled
    #[arg(long, help_heading = "Schedule")]
    disabled: bool,
    /// Inbox Markdown
    #[arg(long, allow_hyphen_values = true, help_heading = "Message")]
    message: Option<String>,
    /// Originating Task the sending Worker claimed (required for message)
    #[arg(long, value_parser = canonical_task, help_heading = "Message")]
    task_id: Option<protocol::TaskId>,
    /// Explicit message intent: notice (default) or decision
    #[arg(long, help_heading = "Message", value_parser = tokens(
        &["notice", "decision"],
        |raw| matches!(raw, "notice" | "decision").then(|| raw.to_string()),
    ))]
    intent: Option<String>,
    /// Suggested decision choice as ID=LABEL (repeatable; requires --intent decision)
    #[arg(
        long = "choice",
        value_name = "ID=LABEL",
        allow_hyphen_values = true,
        help_heading = "Message"
    )]
    choices: Vec<String>,
    /// Key for retrying a Task or message creation
    #[arg(long)]
    idempotency_key: Option<String>,
    /// Capability description (required for capability:<name>)
    #[arg(long)]
    description: Option<String>,
    /// Webhook destination URL (required for webhook:<id>)
    #[arg(long, value_name = "URL", help_heading = "Webhook")]
    url: Option<String>,
    /// Webhook event name (repeatable; required for webhook:<id>)
    #[arg(long = "event", value_name = "NAME", help_heading = "Webhook")]
    events: Vec<String>,
    /// Webhook optional Worker scope filter
    #[arg(long, value_name = "WORKER_ID", value_parser = canonical_worker, help_heading = "Webhook")]
    worker_id: Option<WorkerId>,
    /// Create the webhook enabled (default)
    #[arg(long, help_heading = "Webhook", conflicts_with = "disabled")]
    enabled: bool,
    /// Read the webhook signing secret from standard input
    #[arg(long, help_heading = "Webhook", conflicts_with = "bearer_token_stdin")]
    secret_stdin: bool,
    /// Read the webhook bearer token from standard input
    #[arg(long, help_heading = "Webhook")]
    bearer_token_stdin: bool,
    /// Read one custom static webhook header value from standard input
    #[arg(long, value_name = "NAME", help_heading = "Webhook")]
    header_stdin: Option<String>,
    /// Run a synchronous connectivity test immediately after creating the webhook
    #[arg(long, help_heading = "Webhook")]
    test: bool,
    /// Run as Hub-local Root (required for webtoken and password)
    #[arg(long)]
    local: bool,
    /// Credential tier: admin (default), owner, or readonly
    #[arg(long, value_name = "TIER", value_parser = tokens(&["admin", "owner", "readonly"], ApiCredentialTier::parse))]
    tier: Option<ApiCredentialTier>,
    /// Optional credential display label (at most 64 UTF-8 bytes)
    #[arg(long, allow_hyphen_values = true)]
    label: Option<String>,
}

impl CreateArgs {
    pub(super) fn resolve(self) -> Result<CreateCommand, CliError> {
        let task = [
            ("--title", self.title.is_some()),
            ("--prompt", self.prompt.is_some()),
            ("--space", self.space.is_some()),
            ("--priority", self.priority.is_some()),
        ];
        let schedule = [
            ("--name", self.name.is_some()),
            ("--file", self.file.is_some()),
            ("--next-trigger-at-ms", self.next_trigger_at_ms.is_some()),
            (
                "--repeat-every-seconds",
                self.repeat_every_seconds.is_some(),
            ),
            ("--disabled", self.disabled),
        ];
        let schedule_only = [
            ("--file", self.file.is_some()),
            ("--next-trigger-at-ms", self.next_trigger_at_ms.is_some()),
            (
                "--repeat-every-seconds",
                self.repeat_every_seconds.is_some(),
            ),
            ("--disabled", self.disabled),
        ];
        let name = ("--name", self.name.is_some());
        let description = ("--description", self.description.is_some());
        let local = ("--local", self.local);
        let role_only = [
            ("--prompt-key", self.prompt_key.is_some()),
            ("--tag", !self.tags.is_empty()),
            ("--capability", !self.capabilities.is_empty()),
            ("--preferred-worker-id", self.preferred_worker_id.is_some()),
            (
                "--preferred-executor-kind",
                self.preferred_executor_kind.is_some(),
            ),
            (
                "--preferred-executor-name",
                self.preferred_executor_name.is_some(),
            ),
            ("--preferred-model", self.preferred_model.is_some()),
            ("--timeout-seconds", self.timeout_seconds.is_some()),
            ("--completion-policy", self.completion_policy.is_some()),
        ];
        if !matches!(&self.target, Target::Role(_)) {
            reject("create", &role_only)?;
        }
        let webhook_only = [
            ("--url", self.url.is_some()),
            ("--event", !self.events.is_empty()),
            ("--worker-id", self.worker_id.is_some()),
            ("--enabled", self.enabled),
            ("--secret-stdin", self.secret_stdin),
            ("--bearer-token-stdin", self.bearer_token_stdin),
            ("--header-stdin", self.header_stdin.is_some()),
            ("--test", self.test),
        ];
        if !matches!(&self.target, Target::Webhook(_)) {
            reject("create", &webhook_only)?;
        }
        if matches!(&self.target, Target::Task(word) if word == "message") {
            reject("create message", &task)?;
            reject("create message", &schedule)?;
            reject("create message", &[name, description, local])?;
            let intent = self.intent.as_deref().unwrap_or("notice");
            let decision = match intent {
                "notice" => {
                    if !self.choices.is_empty() {
                        return Err(usage("--choice requires --intent decision"));
                    }
                    None
                }
                "decision" => {
                    let mut choices = Vec::with_capacity(self.choices.len());
                    for raw in self.choices {
                        let (id, label) = match raw.split_once('=') {
                            Some((id, label))
                                if !id.trim().is_empty() && !label.trim().is_empty() =>
                            {
                                (id, label)
                            }
                            _ => return Err(usage("--choice must use nonblank ID=LABEL")),
                        };
                        choices.push(InboxChoice {
                            id: id.to_owned(),
                            label: label.to_owned(),
                        });
                    }
                    Some(InboxDecision { choices })
                }
                _ => unreachable!("clap validates --intent"),
            };
            return Ok(CreateCommand::Message {
                request: protocol::CreateMessageRequest {
                    task_id: required(self.task_id, "create message", "--task-id")?,
                    markdown: required(self.message, "create message", "--message")?,
                    decision,
                },
                idempotency_key: self.idempotency_key,
            });
        }
        if matches!(&self.target, Target::Webhook(_)) {
            reject(
                "create webhook:<id>",
                &[
                    ("--message", self.message.is_some()),
                    ("--intent", self.intent.is_some()),
                    ("--choice", !self.choices.is_empty()),
                ],
            )?;
        } else {
            reject(
                "create",
                &[
                    ("--task-id", self.task_id.is_some()),
                    ("--message", self.message.is_some()),
                    ("--intent", self.intent.is_some()),
                    ("--choice", !self.choices.is_empty()),
                ],
            )?;
        }
        let accepts_key = matches!(&self.target, Target::Task(word) if word == "task")
            || matches!(&self.target, Target::Schedule(id) if id == "schedule");
        if !accepts_key {
            reject(
                "create",
                &[("--idempotency-key", self.idempotency_key.is_some())],
            )?;
        }
        if !matches!(&self.target, Target::CredentialIssue) {
            reject(
                "create",
                &[
                    ("--tier", self.tier.is_some()),
                    ("--label", self.label.is_some()),
                ],
            )?;
        }
        match self.target {
            Target::Role(id) => {
                reject("create role:<name>", &[("--title", self.title.is_some()), ("--prompt", self.prompt.is_some()), name, local])?;
                reject(
                    "create role:<name>",
                    &[
                        ("--next-trigger-at-ms", self.next_trigger_at_ms.is_some()),
                        ("--repeat-every-seconds", self.repeat_every_seconds.is_some()),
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
            Target::Task(word) if word == "task" => {
                reject("create task", &[name, description, local])?;
                reject("create task", &schedule)?;
                Ok(CreateCommand::Task {
                    idempotency_key: self.idempotency_key,
                    title: required(self.title, "create task", "--title")?,
                    prompt: self.prompt,
                    space_id: self.space,
                    priority: self.priority.unwrap_or_default(),
                })
            }
            Target::Schedule(id) if id == "schedule" => {
                reject("create schedule", &task)?;
                reject("create schedule", &[description, local])?;
                let path = required(self.file, "create schedule", "--file")?;
                let definition: protocol::TaskDefinition = read_json_file(&path)?;
                Ok(CreateCommand::Schedule {
                    idempotency_key: self.idempotency_key,
                    request: Box::new(protocol::CreateScheduleRequest {
                        name: required(self.name, "create schedule", "--name")?,
                        definition,
                        next_trigger_at_ms: required(
                            self.next_trigger_at_ms,
                            "create schedule",
                            "--next-trigger-at-ms",
                        )?,
                        repeat_every_seconds: self.repeat_every_seconds,
                        enabled: !self.disabled,
                    }),
                })
            }
            Target::Space(id) => {
                reject("create space:<id>", &task)?;
                reject("create space:<id>", &schedule_only)?;
                reject("create space:<id>", &[description, local])?;
                Ok(CreateCommand::Space {
                    id,
                    name: required(self.name, "create space:<id>", "--name")?,
                })
            }
            Target::Capability(name_value) => {
                reject("create capability:<name>", &task)?;
                reject("create capability:<name>", &schedule)?;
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
                reject(&form, &schedule)?;
                reject(&form, &[name, description])?;
                if !self.local {
                    return Err(require_local(&form));
                }
                Ok(match target {
                    Target::WebToken => CreateCommand::WebToken,
                    _ => CreateCommand::Password,
                })
            }
            Target::CredentialIssue => {
                let form = "create credential";
                reject(form, &task)?;
                reject(form, &schedule)?;
                reject(form, &[name, description])?;
                if self
                    .label
                    .as_deref()
                    .is_some_and(|label| label.len() > MAX_ADMIN_CREDENTIAL_LABEL_BYTES)
                {
                    return Err(usage(format!(
                        "--label must be at most {MAX_ADMIN_CREDENTIAL_LABEL_BYTES} UTF-8 bytes"
                    )));
                }
                Ok(CreateCommand::Credential {
                    tier: self.tier.unwrap_or_default(),
                    label: self.label,
                    local: self.local,
                })
            }
            Target::Webhook(id) => {
                let form = "create webhook:<id>";
                reject(
                    form,
                    &[
                        ("--title", self.title.is_some()),
                        ("--prompt", self.prompt.is_some()),
                        ("--priority", self.priority.is_some()),
                        ("--name", self.name.is_some()),
                        ("--file", self.file.is_some()),
                        ("--next-trigger-at-ms", self.next_trigger_at_ms.is_some()),
                        ("--repeat-every-seconds", self.repeat_every_seconds.is_some()),
                        ("--idempotency-key", self.idempotency_key.is_some()),
                        ("--description", self.description.is_some()),
                        ("--local", self.local),
                    ],
                )?;
                if self.events.is_empty() {
                    return Err(usage("`create webhook:<id>` requires --event <name>"));
                }
                let stdin_flags = usize::from(self.secret_stdin)
                    + usize::from(self.bearer_token_stdin)
                    + usize::from(self.header_stdin.is_some());
                if stdin_flags > 1 {
                    return Err(usage(
                        "at most one of --secret-stdin, --bearer-token-stdin, or --header-stdin may be used",
                    ));
                }
                if let Some(name) = &self.header_stdin {
                    validate_webhook_header_name(name)?;
                }
                let request = protocol::CreateWebhookRequest {
                    id,
                    url: required(self.url, form, "--url")?,
                    events: self.events,
                    space_id: self.space.map(|space| space.as_str().to_owned()),
                    task_id: self.task_id.map(|task| task.as_str().to_owned()),
                    worker_id: self.worker_id.map(|worker| worker.as_str().to_owned()),
                    enabled: !self.disabled,
                    secret: None,
                    bearer_token: None,
                    headers: None,
                };
                Ok(CreateCommand::Webhook {
                    request: Box::new(request),
                    secret_stdin: self.secret_stdin,
                    bearer_token_stdin: self.bearer_token_stdin,
                    header_stdin: self.header_stdin,
                    test: self.test,
                })
            }
            Target::Prompt(_) => Err(usage(
                "Prompts are created or replaced with `update prompt:<id> --file <path>`",
            )),
            Target::Document(_) => Err(usage(
                "Documents are written with `update doc:<id> --file <path> --expected-revision <n>`",
            )),
            other => Err(unsupported(
                "create",
                &other,
                "task, message, space:<id>, capability:<name>, role:<name>, schedule, webhook:<id>, credential, webtoken, or password",
            )),
        }
    }
}

/// Webhook update flags, flattened into `update webhook:<id>`.
#[derive(Args)]
pub(super) struct WebhookUpdateArgs {
    /// Webhook destination URL
    #[arg(long, value_name = "URL", help_heading = "Webhook")]
    url: Option<String>,
    /// Webhook event name (repeatable; replaces the events list)
    #[arg(long = "event", value_name = "NAME", help_heading = "Webhook")]
    events: Vec<String>,
    /// Webhook optional Task scope filter
    #[arg(long, value_name = "TASK_ID", value_parser = canonical_task, help_heading = "Webhook")]
    task_id: Option<protocol::TaskId>,
    /// Webhook optional Worker scope filter
    #[arg(long, value_name = "WORKER_ID", value_parser = canonical_worker, help_heading = "Webhook")]
    worker_id: Option<WorkerId>,
    /// Clear the webhook Space scope filter
    #[arg(long, help_heading = "Webhook")]
    clear_space: bool,
    /// Clear the webhook Task scope filter
    #[arg(long, help_heading = "Webhook")]
    clear_task_id: bool,
    /// Clear the webhook Worker scope filter
    #[arg(long, help_heading = "Webhook")]
    clear_worker_id: bool,
    /// Enable the webhook
    #[arg(long, help_heading = "Webhook", conflicts_with = "disabled")]
    enabled: bool,
    /// Disable the webhook
    #[arg(long, help_heading = "Webhook")]
    disabled: bool,
    /// Read a replacement webhook signing secret from standard input
    #[arg(long, help_heading = "Webhook", conflicts_with_all = ["clear_secret", "bearer_token_stdin"])]
    secret_stdin: bool,
    /// Clear the webhook signing secret
    #[arg(long, help_heading = "Webhook")]
    clear_secret: bool,
    /// Read a replacement webhook bearer token from standard input
    #[arg(long, help_heading = "Webhook", conflicts_with = "clear_bearer_token")]
    bearer_token_stdin: bool,
    /// Clear the webhook bearer token
    #[arg(long, help_heading = "Webhook")]
    clear_bearer_token: bool,
    /// Read one custom static webhook header value from standard input
    #[arg(
        long,
        value_name = "NAME",
        help_heading = "Webhook",
        conflicts_with_all = ["clear_header", "clear_headers"]
    )]
    header_stdin: Option<String>,
    /// Clear one custom static webhook header by name (repeatable)
    #[arg(long = "clear-header", value_name = "NAME", help_heading = "Webhook")]
    clear_header: Vec<String>,
    /// Clear every custom static webhook header
    #[arg(long, help_heading = "Webhook", conflicts_with = "clear_header")]
    clear_headers: bool,
}

/// Runtime settings update flags, flattened into `update settings`.
#[derive(Args)]
pub(super) struct RuntimeSettingsUpdateArgs {
    /// Runtime settings: archive retention in days (positive)
    #[arg(
        long,
        value_name = "N",
        value_parser = clap::value_parser!(u64).range(1..),
        help_heading = "Runtime Settings",
        conflicts_with = "clear_archive_retention_days"
    )]
    archive_retention_days: Option<u64>,
    /// Runtime settings: clear the archive retention override back to the hub.yaml default
    #[arg(
        long,
        help_heading = "Runtime Settings",
        conflicts_with = "archive_retention_days"
    )]
    clear_archive_retention_days: bool,
    /// Runtime settings: Remote MCP safety mode
    #[arg(
        long,
        value_name = "MODE",
        value_parser = tokens(&["read_only", "light_actions", "full"], McpMode::parse),
        help_heading = "Runtime Settings"
    )]
    mcp_mode: Option<McpMode>,
    /// Runtime settings: accept a per-device Admin CLI bearer on Remote MCP
    #[arg(
        long,
        value_name = "BOOL",
        value_parser = BoolishValueParser::new(),
        help_heading = "Runtime Settings"
    )]
    mcp_allow_admin_token: Option<bool>,
    /// Runtime settings: OAuth subject allowlist entry (repeatable, replaces the list)
    #[arg(
        long = "mcp-allowed-subject",
        value_name = "SUBJECT",
        help_heading = "Runtime Settings"
    )]
    mcp_allowed_subjects: Vec<String>,
    /// Runtime settings: OAuth email allowlist entry (repeatable, replaces the list)
    #[arg(
        long = "mcp-allowed-email",
        value_name = "EMAIL",
        help_heading = "Runtime Settings"
    )]
    mcp_allowed_emails: Vec<String>,
}

/// `update <target>`; each target accepts only its own flags.
#[derive(Args)]
pub(super) struct UpdateArgs {
    /// <task-id>, message:<id>, worker:<id>, space:<id>, webhook:<id>, prompt:<id>, schedule:<id>, policy, or settings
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
    /// Key for retrying a Task or message edit
    #[arg(long)]
    idempotency_key: Option<String>,
    /// Task: JSON object of fields to change; prompt or document: UTF-8 Markdown file; role: Role JSON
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
    /// Role: native model passed verbatim
    #[arg(long, value_name = "MODEL")]
    preferred_model: Option<String>,
    /// Role: execution timeout in seconds
    #[arg(long, value_name = "N")]
    timeout_seconds: Option<u64>,
    /// Worker or Space name
    #[arg(long)]
    name: Option<String>,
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
    /// Access level for --grant-worker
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

/// `update worker-config` flags, kept in their own Args group.
#[derive(Args)]
pub(super) struct WorkerConfigUpdateArgs {
    /// Slot count (0..=256)
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u16).range(0..=256), help_heading = "Worker config")]
    slots: Option<u16>,
    /// Add one capability (repeatable)
    #[arg(long = "add-capability", value_name = "NAME", value_parser = capability_name, help_heading = "Worker config")]
    add_capabilities: Vec<String>,
    /// Remove one capability (repeatable)
    #[arg(long = "remove-capability", value_name = "NAME", value_parser = capability_name, help_heading = "Worker config")]
    remove_capabilities: Vec<String>,
    /// Add an Executor by kind, acp:<alias>, or acp alias (repeatable)
    #[arg(
        long = "add-executor",
        value_name = "EXECUTOR",
        help_heading = "Worker config"
    )]
    add_executors: Vec<String>,
    /// Remove an Executor by kind, acp:<alias>, or acp alias (repeatable)
    #[arg(
        long = "remove-executor",
        value_name = "EXECUTOR",
        help_heading = "Worker config"
    )]
    remove_executors: Vec<String>,
    /// Replace one Executor's models as EXECUTOR=MODEL[,MODEL...] (repeatable)
    #[arg(
        long = "set-executor-models",
        value_name = "EXECUTOR=MODELS",
        allow_hyphen_values = true,
        help_heading = "Worker config"
    )]
    set_executor_models: Vec<String>,
}

impl UpdateArgs {
    pub(super) fn resolve(self) -> Result<UpdateCommand, CliError> {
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
        let settings_flags = [
            (
                "--archive-retention-days",
                self.settings.archive_retention_days.is_some(),
            ),
            (
                "--clear-archive-retention-days",
                self.settings.clear_archive_retention_days,
            ),
            ("--mcp-mode", self.settings.mcp_mode.is_some()),
            (
                "--mcp-allow-admin-token",
                self.settings.mcp_allow_admin_token.is_some(),
            ),
            (
                "--mcp-allowed-subject",
                !self.settings.mcp_allowed_subjects.is_empty(),
            ),
            (
                "--mcp-allowed-email",
                !self.settings.mcp_allowed_emails.is_empty(),
            ),
        ];
        let worker_config_flags = [
            ("--slots", self.worker_config.slots.is_some()),
            (
                "--add-capability",
                !self.worker_config.add_capabilities.is_empty(),
            ),
            (
                "--remove-capability",
                !self.worker_config.remove_capabilities.is_empty(),
            ),
            (
                "--add-executor",
                !self.worker_config.add_executors.is_empty(),
            ),
            (
                "--remove-executor",
                !self.worker_config.remove_executors.is_empty(),
            ),
            (
                "--set-executor-models",
                !self.worker_config.set_executor_models.is_empty(),
            ),
        ];
        let (form, inapplicable): (&str, Vec<_>) =
            match &self.target {
                Target::Message(_) => (
                    "update message:<id>",
                    vec![
                        file,
                        expected_revision,
                        name,
                        tier,
                        draining,
                        auto_approve,
                        grant_worker,
                        access,
                        revoke_worker,
                    ],
                ),
                Target::Task(_) => (
                    "update <task-id>",
                    vec![
                        expected_revision,
                        name,
                        tier,
                        draining,
                        auto_approve,
                        grant_worker,
                        access,
                        revoke_worker,
                    ],
                ),
                Target::Worker(_) => (
                    "update worker:<id>",
                    vec![
                        key,
                        file,
                        expected_revision,
                        auto_approve,
                        grant_worker,
                        access,
                        revoke_worker,
                    ],
                ),
                Target::Space(_) => (
                    "update space:<id>",
                    vec![key, file, expected_revision, tier, draining, auto_approve],
                ),
                Target::Prompt(_) => (
                    "update prompt:<id>",
                    vec![
                        key,
                        expected_revision,
                        name,
                        tier,
                        draining,
                        auto_approve,
                        grant_worker,
                        access,
                        revoke_worker,
                    ],
                ),
                Target::Document(_) => (
                    "update doc:<id>",
                    vec![
                        key,
                        name,
                        tier,
                        draining,
                        auto_approve,
                        grant_worker,
                        access,
                        revoke_worker,
                    ],
                ),
                Target::Policy => (
                    "update policy",
                    vec![
                        key,
                        file,
                        expected_revision,
                        name,
                        tier,
                        draining,
                        grant_worker,
                        access,
                        revoke_worker,
                    ],
                ),
                Target::Settings => (
                    "update settings",
                    vec![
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
                    ],
                ),
                Target::Schedule(_) => (
                    "update schedule:<id>",
                    vec![
                        expected_revision,
                        tier,
                        draining,
                        auto_approve,
                        grant_worker,
                        access,
                        revoke_worker,
                    ],
                ),
                Target::Role(_) => (
                    "update role:<name>",
                    vec![key, name, tier, draining, auto_approve, grant_worker, access, revoke_worker],
                ),
                Target::Webhook(_) => (
                    "update webhook:<id>",
                    vec![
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
                    ],
                ),
                Target::WorkerConfig => (
                    "update worker-config",
                    vec![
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
                    ],
                ),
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
        reject(form, &inapplicable)?;
        if !matches!(self.target, Target::Settings) {
            reject(form, &settings_flags)?;
        }
        if !matches!(self.target, Target::Webhook(_)) {
            reject(
                form,
                &[
                    ("--url", self.webhook.url.is_some()),
                    ("--event", !self.webhook.events.is_empty()),
                    ("--task-id", self.webhook.task_id.is_some()),
                    ("--worker-id", self.webhook.worker_id.is_some()),
                    ("--clear-space", self.webhook.clear_space),
                    ("--clear-task-id", self.webhook.clear_task_id),
                    ("--clear-worker-id", self.webhook.clear_worker_id),
                    ("--enabled", self.webhook.enabled),
                    ("--disabled", self.webhook.disabled),
                    ("--secret-stdin", self.webhook.secret_stdin),
                    ("--clear-secret", self.webhook.clear_secret),
                    ("--bearer-token-stdin", self.webhook.bearer_token_stdin),
                    ("--clear-bearer-token", self.webhook.clear_bearer_token),
                    ("--header-stdin", self.webhook.header_stdin.is_some()),
                    ("--clear-header", !self.webhook.clear_header.is_empty()),
                    ("--clear-headers", self.webhook.clear_headers),
                ],
            )?;
        }
        Ok(match self.target {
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
            Target::Space(id) => {
                if self.name.is_some() {
                    if grant_worker.1 || access.1 || revoke_worker.1 {
                        return Err(usage(
                            "update space:<id> accepts exactly one of --name, --grant-worker, \
                             or --revoke-worker",
                        ));
                    }
                    UpdateCommand::Space {
                        id,
                        name: required(self.name, form, "--name")?,
                    }
                } else if grant_worker.1 {
                    if revoke_worker.1 {
                        return Err(usage(
                            "--grant-worker and --revoke-worker cannot be combined",
                        ));
                    }
                    let level = required(
                        self.access,
                        form,
                        "--access read|collaborate with --grant-worker",
                    )?;
                    UpdateCommand::SpaceGrant {
                        id,
                        worker_id: required(self.grant_worker, form, "--grant-worker <worker-id>")?,
                        level,
                    }
                } else if revoke_worker.1 {
                    if access.1 {
                        return Err(usage("--access applies only with --grant-worker"));
                    }
                    UpdateCommand::SpaceRevoke {
                        id,
                        worker_id: required(
                            self.revoke_worker,
                            form,
                            "--revoke-worker <worker-id>",
                        )?,
                    }
                } else if access.1 {
                    Err(usage("--access requires --grant-worker"))?
                } else {
                    return Err(usage(
                        "update space:<id> requires --name, --grant-worker --access <level>, \
                         or --revoke-worker <worker-id>",
                    ));
                }
            }
            Target::Role(id) => {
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
                UpdateCommand::Role {
                    name: id,
                    request: Box::new(request),
                }
            }
            Target::Webhook(id) => {
                let webhook = self.webhook;
                if webhook.clear_space && self.task.space.is_some() {
                    return Err(usage("--space and --clear-space cannot be combined"));
                }
                if webhook.clear_task_id && webhook.task_id.is_some() {
                    return Err(usage("--task-id and --clear-task-id cannot be combined"));
                }
                if webhook.clear_worker_id && webhook.worker_id.is_some() {
                    return Err(usage(
                        "--worker-id and --clear-worker-id cannot be combined",
                    ));
                }
                let stdin_flags = usize::from(webhook.secret_stdin)
                    + usize::from(webhook.bearer_token_stdin)
                    + usize::from(webhook.header_stdin.is_some());
                if stdin_flags > 1 {
                    return Err(usage(
                        "at most one of --secret-stdin, --bearer-token-stdin, or --header-stdin may be used",
                    ));
                }
                if let Some(name) = &webhook.header_stdin {
                    validate_webhook_header_name(name)?;
                }
                for name in &webhook.clear_header {
                    validate_webhook_header_name(name)?;
                }
                let space_id = if webhook.clear_space {
                    Some(None)
                } else {
                    self.task
                        .space
                        .as_ref()
                        .map(|space| Some(space.as_str().to_owned()))
                };
                let task_id = if webhook.clear_task_id {
                    Some(None)
                } else {
                    webhook
                        .task_id
                        .as_ref()
                        .map(|task| Some(task.as_str().to_owned()))
                };
                let worker_id = if webhook.clear_worker_id {
                    Some(None)
                } else {
                    webhook
                        .worker_id
                        .as_ref()
                        .map(|worker| Some(worker.as_str().to_owned()))
                };
                let enabled = if webhook.enabled {
                    Some(true)
                } else if webhook.disabled {
                    Some(false)
                } else {
                    None
                };
                let events = if webhook.events.is_empty() {
                    None
                } else {
                    Some(webhook.events.clone())
                };
                let headers = webhook.clear_headers.then_some(None);
                let headers_patch =
                    (!webhook.clear_header.is_empty()).then(|| protocol::WebhookHeadersPatch {
                        set: std::collections::BTreeMap::new(),
                        clear: webhook.clear_header.clone(),
                    });
                let request = protocol::UpdateWebhookRequest {
                    url: webhook.url.clone(),
                    events,
                    space_id,
                    task_id,
                    worker_id,
                    enabled,
                    secret: webhook.clear_secret.then_some(None),
                    bearer_token: webhook.clear_bearer_token.then_some(None),
                    headers,
                    headers_patch,
                };
                let has_stdin = webhook.secret_stdin
                    || webhook.bearer_token_stdin
                    || webhook.header_stdin.is_some();
                if request.is_empty() && !has_stdin {
                    return Err(usage(
                        "update webhook:<id> requires at least one of --url, --event, --space, \
                         --task-id, --worker-id, --clear-space, --clear-task-id, \
                         --clear-worker-id, --enabled, --disabled, --secret-stdin, \
                         --clear-secret, --bearer-token-stdin, --clear-bearer-token, \
                         --header-stdin, --clear-header, or --clear-headers",
                    ));
                }
                UpdateCommand::Webhook {
                    id,
                    request: Box::new(request),
                    secret_stdin: webhook.secret_stdin,
                    bearer_token_stdin: webhook.bearer_token_stdin,
                    header_stdin: webhook.header_stdin,
                }
            }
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
            Target::Settings => {
                let settings = self.settings;
                let mut request = protocol::UpdateRuntimeSettingsRequest::default();
                if let Some(days) = settings.archive_retention_days {
                    request.archive_retention_days = RuntimeSettingUpdate::Set(days);
                } else if settings.clear_archive_retention_days {
                    request.archive_retention_days = RuntimeSettingUpdate::Reset;
                }
                if let Some(mode) = settings.mcp_mode {
                    request.mcp_mode = RuntimeSettingUpdate::Set(mode);
                }
                if let Some(allow) = settings.mcp_allow_admin_token {
                    request.mcp_allow_admin_token = RuntimeSettingUpdate::Set(allow);
                }
                if !settings.mcp_allowed_subjects.is_empty() {
                    request.mcp_oauth_allowed_subjects =
                        RuntimeSettingUpdate::Set(settings.mcp_allowed_subjects);
                }
                if !settings.mcp_allowed_emails.is_empty() {
                    request.mcp_oauth_allowed_emails =
                        RuntimeSettingUpdate::Set(settings.mcp_allowed_emails);
                }
                if request.is_empty() {
                    return Err(usage(
                        "update settings requires at least one runtime setting flag",
                    ));
                }
                UpdateCommand::Settings { request }
            }
            Target::WorkerConfig => {
                let replace_capabilities = self.task.capabilities.clone();
                if replace_capabilities.is_some()
                    && (!self.worker_config.add_capabilities.is_empty()
                        || !self.worker_config.remove_capabilities.is_empty())
                {
                    return Err(usage(
                        "--capability cannot be combined with --add-capability or --remove-capability",
                    ));
                }
                if self.worker_config.slots.is_none()
                    && replace_capabilities.is_none()
                    && self.worker_config.add_capabilities.is_empty()
                    && self.worker_config.remove_capabilities.is_empty()
                    && self.worker_config.add_executors.is_empty()
                    && self.worker_config.remove_executors.is_empty()
                    && self.worker_config.set_executor_models.is_empty()
                {
                    return Err(usage(
                        "update worker-config requires at least one of --slots, --capability, \
                         --add-capability, --remove-capability, --add-executor, \
                         --remove-executor, or --set-executor-models",
                    ));
                }
                let add_executors = self
                    .worker_config
                    .add_executors
                    .iter()
                    .map(|raw| parse_worker_config_executor(raw))
                    .collect::<Result<Vec<_>, _>>()?;
                let remove_executors = self
                    .worker_config
                    .remove_executors
                    .iter()
                    .map(|raw| parse_worker_config_executor(raw))
                    .collect::<Result<Vec<_>, _>>()?;
                let set_executor_models = self
                    .worker_config
                    .set_executor_models
                    .iter()
                    .map(|raw| parse_worker_config_executor_models(raw))
                    .collect::<Result<Vec<_>, _>>()?;
                UpdateCommand::WorkerConfig(WorkerConfigUpdate {
                    slots: self.worker_config.slots,
                    replace_capabilities,
                    add_capabilities: self.worker_config.add_capabilities,
                    remove_capabilities: self.worker_config.remove_capabilities,
                    add_executors,
                    remove_executors,
                    set_executor_models,
                })
            }
            _ => UpdateCommand::Policy {
                auto_approve: required(self.auto_approve, form, "--auto-approve")?,
            },
        })
    }
}

fn parse_worker_config_executor(raw: &str) -> Result<WorkerConfigExecutor, CliError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(usage("executor must not be blank"));
    }
    if let Some((kind_raw, alias)) = raw.split_once(':') {
        let kind = ExecutorKind::parse(kind_raw).ok_or_else(|| {
            usage(format!(
                "executor kind must be claude, codex, pi, acp, or process, got {kind_raw:?}"
            ))
        })?;
        if kind != ExecutorKind::Acp {
            return Err(usage(format!(
                "only acp executors accept a name alias, got kind {kind_raw:?}"
            )));
        }
        if !protocol::is_executor_name(alias) {
            return Err(usage(format!(
                "an acp executor alias must match [a-z0-9][a-z0-9-]* (at most 32 characters), got {alias:?}"
            )));
        }
        return Ok(WorkerConfigExecutor {
            kind,
            name: Some(alias.to_owned()),
        });
    }
    if let Some(kind) = ExecutorKind::parse(raw) {
        return Ok(WorkerConfigExecutor { kind, name: None });
    }
    if protocol::is_executor_name(raw) {
        return Ok(WorkerConfigExecutor {
            kind: ExecutorKind::Acp,
            name: Some(raw.to_owned()),
        });
    }
    Err(usage(format!(
        "executor must be a kind (claude, codex, pi, acp, process), acp:<alias>, or a valid acp alias, got {raw:?}"
    )))
}

fn parse_worker_config_executor_models(raw: &str) -> Result<WorkerConfigExecutorModels, CliError> {
    let (target, models) = raw
        .split_once('=')
        .ok_or_else(|| usage("--set-executor-models must use EXECUTOR=MODEL[,MODEL...]"))?;
    let executor = parse_worker_config_executor(target)?;
    let models = if models.is_empty() {
        Vec::new()
    } else {
        models
            .split(',')
            .map(|model| {
                let model = model.trim();
                if model.is_empty() {
                    Err(usage("--set-executor-models model names must not be blank"))
                } else {
                    Ok(model.to_owned())
                }
            })
            .collect::<Result<Vec<_>, _>>()?
    };
    Ok(WorkerConfigExecutorModels { executor, models })
}

pub(super) fn approve(target: Target, local: bool) -> Result<AuthCommand, CliError> {
    match target {
        Target::Worker(_) if local => Err(usage(
            "`--local` is not valid with approve; Worker approval uses the Hub API",
        )),
        Target::Worker(id) => Ok(AuthCommand::ApproveWorker { id }),
        other => Err(unsupported("approve", &other, "worker:<id>")),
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
fn validate_webhook_header_name(raw: &str) -> Result<(), CliError> {
    if !protocol::is_webhook_header_name(raw) || protocol::is_reserved_webhook_header_name(raw) {
        return Err(usage(format!(
            "a custom webhook header name must match [A-Za-z0-9-]+ and not be reserved, got {raw:?}"
        )));
    }
    Ok(())
}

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

pub(super) fn require_local(form: &str) -> CliError {
    usage(format!(
        "{form} is a Hub-local Root operation and requires --local; run it on the Hub host as \
         the OS administrator"
    ))
}
