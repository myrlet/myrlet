//! `create <target>` args and resolution over typed locators.

use clap::Args;
use protocol::{
    ApiCredentialTier, CompletionPolicy, ExecutorKind, InboxChoice, InboxDecision, SpaceId,
    TaskPriority, WorkerId, MAX_ADMIN_CREDENTIAL_LABEL_BYTES,
};

use super::super::locator::{
    canonical_space, canonical_task, canonical_worker, capability_name, create_target,
    executor_name, tokens, Target,
};
use super::super::{read_json_file, usage, CreateCommand};
use super::helpers::{reject, require_local, required, unsupported};
use crate::CliError;

mod role;
mod webhook;

const ROLE_EXECUTOR_KINDS: &[&str] = &["claude", "codex", "pi", "acp", "process"];
const ROLE_COMPLETION_POLICIES: &[&str] = &["auto", "manual"];

/// `create <target>`; each target accepts only its own flags.
#[derive(Args)]
pub(crate) struct CreateArgs {
    /// task, message, space:<id>, capability:<name>, role:<name>, schedule, webhook:<id>, credential, webtoken, or password
    #[arg(value_parser = create_target)]
    target: Target,
    /// Draft Task title (required for task)
    #[arg(long, allow_hyphen_values = true, help_heading = "Task")]
    title: Option<String>,
    /// Optional draft instructions; trigger releases the draft
    #[arg(long, allow_hyphen_values = true, help_heading = "Task")]
    prompt: Option<String>,
    /// Draft Space (default general), Role default or webhook filter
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
    /// Role: hard requirement; Workers must match all names (repeatable)
    #[arg(long = "capability", value_name = "NAME", value_parser = capability_name)]
    capabilities: Vec<String>,
    /// Role: prefer this Worker without excluding others
    #[arg(long, value_name = "WORKER_ID", value_parser = canonical_worker)]
    preferred_worker_id: Option<WorkerId>,
    /// Role: soft Executor preference (claude, codex, pi, acp, process); other kinds may claim
    #[arg(long, value_name = "KIND", value_parser = tokens(ROLE_EXECUTOR_KINDS, ExecutorKind::parse))]
    preferred_executor_kind: Option<ExecutorKind>,
    /// Role: soft named ACP Executor instance preference
    #[arg(long, value_name = "NAME", value_parser = executor_name)]
    preferred_executor_name: Option<String>,
    /// Role: soft model preference passed verbatim to the Harness, not a claim constraint
    #[arg(long, value_name = "MODEL")]
    preferred_model: Option<String>,
    /// Role: whole execution limit in seconds, including idle time
    #[arg(long, value_name = "N")]
    timeout_seconds: Option<u64>,
    /// Role: auto (default) closes on the next ordinary Round settlement and releases the Slot on Finish.
    /// After interruption the Task stays idle and retains its Slot. With manual the Task stays idle for Chat or append (PRs, standing reviewers)
    #[arg(long, value_name = "POLICY", value_parser = tokens(ROLE_COMPLETION_POLICIES, CompletionPolicy::parse))]
    completion_policy: Option<CompletionPolicy>,
    /// Name of the Space or standalone Schedule (required)
    #[arg(long)]
    name: Option<String>,
    /// TaskDefinition JSON for a Schedule (required) or full Role JSON instead of inline Role fields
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
    /// Nonblank Inbox Markdown up to 64 KiB
    #[arg(long, allow_hyphen_values = true, help_heading = "Message")]
    message: Option<String>,
    /// Claimed Task for an Inbox message (required) or webhook Task filter
    #[arg(long, value_parser = canonical_task, help_heading = "Message")]
    task_id: Option<protocol::TaskId>,
    /// notice (default) is passive. Only decision asks for an Owner answer in Web Pending Decisions; use --choice for options
    #[arg(long, help_heading = "Message", value_parser = tokens(
        &["notice", "decision"],
        |raw| matches!(raw, "notice" | "decision").then(|| raw.to_string()),
    ))]
    intent: Option<String>,
    /// Offer ID=LABEL with --intent decision (up to 16); omit for a free-text question
    #[arg(
        long = "choice",
        value_name = "ID=LABEL",
        allow_hyphen_values = true,
        help_heading = "Message"
    )]
    choices: Vec<String>,
    /// Reuse when retrying creation of a draft, Schedule or message; generated if omitted
    #[arg(long)]
    idempotency_key: Option<String>,
    /// Required capability description or optional Role description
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
    /// Run as Hub-local Root (optional for credential; required for webtoken and password)
    #[arg(long)]
    local: bool,
    /// admin (default) manages the Hub; owner coordinates Tasks; readonly observes globally
    #[arg(long, value_name = "TIER", value_parser = tokens(&["admin", "owner", "readonly"], ApiCredentialTier::parse))]
    tier: Option<ApiCredentialTier>,
    /// Optional credential display label (at most 64 UTF-8 bytes)
    #[arg(long, allow_hyphen_values = true)]
    label: Option<String>,
}

impl CreateArgs {
    pub(crate) fn resolve(self) -> Result<CreateCommand, CliError> {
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
            reject(
                "create message",
                &[
                    ("--tier", self.tier.is_some()),
                    ("--label", self.label.is_some()),
                ],
            )?;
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
                _ => return Err(usage("--intent must be notice or decision")),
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
        match self.target.clone() {
            Target::Role(id) => self.resolve_role(id),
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
            Target::Webhook(id) => self.resolve_webhook(id),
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
