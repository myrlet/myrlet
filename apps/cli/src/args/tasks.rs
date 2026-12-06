//! Parser for the `tasks` subcommands.

use myrlet_protocol::{
    is_capability_name, ExecutorKind, TaskDefinition, TaskExecution, TaskId, TaskRouting,
    TaskStatus, TaskTreeDirection, WorkerId, WorkspaceId, MAX_REQUIRED_CAPABILITIES,
};

use crate::CliError;

use super::{
    flagsets, parse_executor_kind, unknown_subcommand, usage, RawArgs, Scanner, TasksCommand,
};

/// The `tasks` subcommand names, used only for did-you-mean hints.
const TASKS_COMMANDS: &[&str] = &[
    "list",
    "show",
    "tree",
    "activity",
    "eligibility",
    "submit",
    "retry",
    "import",
    "update",
    "cancel",
    "finish",
    "take",
];

/// A partial edit to one `TaskRouting`, distinguishing "leave unchanged" from "clear".
///
/// Each field is `None` when absent from the command line; `Some(None)` clears an optional
/// preference; `Some(Some(..))` or a capability list replaces the stored value.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TaskRoutingUpdate {
    pub required_capabilities: Option<Vec<String>>,
    pub preferred_worker_id: Option<Option<WorkerId>>,
    pub preferred_role: Option<Option<String>>,
    pub preferred_executor_kind: Option<Option<ExecutorKind>>,
}

impl TaskRoutingUpdate {
    /// Whether no routing flag was supplied.
    pub fn is_empty(&self) -> bool {
        self.required_capabilities.is_none()
            && self.preferred_worker_id.is_none()
            && self.preferred_role.is_none()
            && self.preferred_executor_kind.is_none()
    }

    /// Apply this partial edit on top of the Task's current routing.
    ///
    /// The result is a complete `TaskRouting` because `PendingTaskUpdate.routing` replaces
    /// the stored routing wholesale; merging here keeps untouched fields unchanged.
    pub fn apply_to(&self, current: &TaskRouting) -> TaskRouting {
        TaskRouting {
            required_capabilities: self
                .required_capabilities
                .clone()
                .unwrap_or_else(|| current.required_capabilities.clone()),
            preferred_worker_id: match &self.preferred_worker_id {
                Some(value) => value.clone(),
                None => current.preferred_worker_id.clone(),
            },
            preferred_role: match &self.preferred_role {
                Some(value) => value.clone(),
                None => current.preferred_role.clone(),
            },
            preferred_executor_kind: match &self.preferred_executor_kind {
                Some(value) => *value,
                None => current.preferred_executor_kind,
            },
        }
    }
}

pub(super) fn parse(scanner: &mut Scanner) -> Result<TasksCommand, CliError> {
    match scanner.take_token().as_deref() {
        Some("list") => {
            let mut raw = RawArgs::parse(scanner, "tasks list", flagsets::TASKS_LIST)?;
            let limit = raw.number::<usize>("--limit")?;
            let status = match raw.single("--status")?.as_deref() {
                None => None,
                Some(raw_status) => Some(parse_status(raw_status)?),
            };
            let parent_task_id = raw.single("--parent-task-id")?.map(TaskId::new);
            let workspace_id = raw.single("--workspace")?.map(WorkspaceId::new);
            let claimed_worker_id = raw.single("--claimed-worker-id")?.map(WorkerId::new);
            let owner_worker_id = raw.single("--owner-worker-id")?.map(WorkerId::new);
            let cursor = raw.single("--cursor")?;
            raw.finish("tasks list")?;
            Ok(TasksCommand::List {
                limit,
                status,
                parent_task_id,
                workspace_id,
                claimed_worker_id,
                owner_worker_id,
                cursor,
            })
        }
        Some("show") => {
            let mut raw = RawArgs::parse(scanner, "tasks show", &[])?;
            let id = raw.positional("tasks show <id>")?;
            raw.finish("tasks show")?;
            Ok(TasksCommand::Show { id })
        }
        Some("tree") => parse_tree(scanner),
        Some("activity") => parse_activity(scanner),
        Some("eligibility") => {
            let mut raw = RawArgs::parse(scanner, "tasks eligibility", &[])?;
            let id = raw.positional("tasks eligibility <id>")?;
            raw.finish("tasks eligibility")?;
            Ok(TasksCommand::Eligibility { id })
        }
        Some("submit") => parse_submit(scanner),
        Some("retry") => {
            let mut raw = RawArgs::parse(scanner, "tasks retry", flagsets::TASKS_RETRY)?;
            let id = raw.positional("tasks retry <id>")?;
            let idempotency_key = raw.single("--idempotency-key")?;
            raw.finish("tasks retry")?;
            Ok(TasksCommand::Retry {
                id,
                idempotency_key,
            })
        }
        Some("import") => parse_import(scanner),
        Some("update") => parse_update(scanner),
        Some("cancel") => parse_cancel(scanner),
        Some("finish") => parse_finish(scanner),
        Some("take") => parse_take(scanner),
        Some(other) => Err(unknown_subcommand("tasks", other, TASKS_COMMANDS)),
        None => Err(usage("tasks requires a command")),
    }
}

fn parse_tree(scanner: &mut Scanner) -> Result<TasksCommand, CliError> {
    let mut raw = RawArgs::parse(scanner, "tasks tree", flagsets::TASKS_TREE)?;
    let id = raw.positional("tasks tree <id>")?;
    let direction = match raw.single("--direction")?.as_deref() {
        None | Some("descendants") => TaskTreeDirection::Descendants,
        Some("ancestors") => TaskTreeDirection::Ancestors,
        Some(other) => return Err(usage(format!("invalid --direction {other:?}"))),
    };
    let max_depth = raw.number::<u8>("--max-depth")?;
    let limit = raw.number::<usize>("--limit")?;
    raw.finish("tasks tree")?;
    Ok(TasksCommand::Tree {
        id,
        direction,
        max_depth,
        limit,
    })
}

fn parse_activity(scanner: &mut Scanner) -> Result<TasksCommand, CliError> {
    let mut raw = RawArgs::parse(scanner, "tasks activity", flagsets::TASKS_ACTIVITY)?;
    let id = raw.positional("tasks activity <id>")?;
    let after = raw.number::<u64>("--after")?;
    let limit = raw.number::<usize>("--limit")?;
    raw.finish("tasks activity")?;
    Ok(TasksCommand::Activity { id, after, limit })
}

/// `tasks submit --file <def.json>` or inline `--title/--prompt` flags.
fn parse_submit(scanner: &mut Scanner) -> Result<TasksCommand, CliError> {
    let mut raw = RawArgs::parse(scanner, "tasks submit", flagsets::TASKS_SUBMIT)?;
    let idempotency_key = raw.single("--idempotency-key")?;
    let file = raw.single("--file")?;
    let title = raw.single("--title")?;
    let prompt = raw.single("--prompt")?;
    let (file, definition) = match (file, title, prompt) {
        (Some(file), None, None) => (Some(file), None),
        (None, Some(title), Some(prompt)) => (
            None,
            Some(Box::new(TaskDefinition {
                client_ref: None,
                parent_task_id: raw.single("--parent-task-id")?.map(TaskId::new),
                source_task_id: raw.single("--source-task-id")?.map(TaskId::new),
                dependencies: raw
                    .list("--depends-on")
                    .into_iter()
                    .map(TaskId::new)
                    .collect(),
                workspace_id: raw
                    .single("--workspace")?
                    .map(WorkspaceId::new)
                    .unwrap_or_else(myrlet_protocol::default_workspace_id),
                tags: raw.list("--tag"),
                title,
                prompt,
                input: parse_json_value(raw.single("--input")?, "--input")?,
                expected_output: parse_json_value(
                    raw.single("--expected-output")?,
                    "--expected-output",
                )?,
                external_references: raw.list("--ref"),
                routing: TaskRouting {
                    required_capabilities: parse_capabilities(raw.list("--capability"))?,
                    preferred_worker_id: raw
                        .single("--preferred-worker-id")?
                        .map(|worker_id| parse_worker_id(&worker_id))
                        .transpose()?,
                    preferred_role: raw
                        .single("--preferred-role")?
                        .map(|role| parse_role_value(&role))
                        .transpose()?,
                    preferred_executor_kind: raw
                        .single("--preferred-executor-kind")?
                        .map(|kind| parse_executor_kind(&kind))
                        .transpose()?,
                },
                execution: TaskExecution {
                    preferred_model: raw.single("--preferred-model")?,
                    timeout_seconds: raw.number::<u64>("--timeout-seconds")?,
                    parameters: serde_json::Map::new(),
                },
                metadata: serde_json::Map::new(),
            })),
        ),
        (Some(_), ..) => return Err(usage("--file cannot be combined with --title/--prompt")),
        (None, None, None) => {
            return Err(usage(
                "tasks submit requires --file or --title and --prompt",
            ))
        }
        _ => return Err(usage("tasks submit requires both --title and --prompt")),
    };
    raw.finish("tasks submit")?;
    Ok(TasksCommand::Submit {
        file,
        idempotency_key,
        definition,
    })
}

fn parse_import(scanner: &mut Scanner) -> Result<TasksCommand, CliError> {
    let mut raw = RawArgs::parse(scanner, "tasks import", flagsets::TASKS_IMPORT)?;
    let file = raw.required("--file")?;
    let idempotency_key = raw.single("--idempotency-key")?;
    raw.finish("tasks import")?;
    Ok(TasksCommand::Import {
        file,
        idempotency_key,
    })
}

fn parse_update(scanner: &mut Scanner) -> Result<TasksCommand, CliError> {
    let mut raw = RawArgs::parse(scanner, "tasks update", flagsets::TASKS_UPDATE)?;
    let id = raw.positional("tasks update <id>")?;
    let idempotency_key = raw.single("--idempotency-key")?;
    let dependencies = if raw.present("--depends-on") {
        Some(raw.list("--depends-on"))
    } else {
        None
    };
    let title = raw.single("--title")?;
    let prompt = raw.single("--prompt")?;
    let workspace_id = raw.single("--workspace")?.map(WorkspaceId::new);
    let routing = parse_routing_update(&mut raw)?;
    let file = raw.single("--file")?;
    raw.finish("tasks update")?;
    if dependencies.is_none()
        && title.is_none()
        && prompt.is_none()
        && workspace_id.is_none()
        && routing.is_empty()
        && file.is_none()
    {
        return Err(usage(
            "tasks update requires at least one of --title, --prompt, --workspace, \
             --depends-on, --file, or a routing flag (see `myrlet --help`)",
        ));
    }
    Ok(TasksCommand::Update {
        id,
        idempotency_key,
        dependencies,
        workspace_id,
        title,
        prompt,
        routing,
        file,
    })
}

/// Parse every routing flag for `tasks update`, resolving "replace" vs "clear" conflicts.
///
/// A preference is set with its value flag and cleared with its `--clear-…` flag; giving
/// both for the same preference is a usage error. `--capability` replaces the whole list
/// and `--clear-capabilities` empties it; listing a capability together with
/// `--clear-capabilities` is also a conflict.
fn parse_routing_update(raw: &mut RawArgs) -> Result<TaskRoutingUpdate, CliError> {
    let clear_capabilities = raw.flag("--clear-capabilities");
    let required_capabilities = match (raw.present("--capability"), clear_capabilities) {
        (true, true) => {
            return Err(usage(
                "--capability and --clear-capabilities cannot be combined",
            ))
        }
        (true, false) => Some(parse_capabilities(raw.list("--capability"))?),
        (false, true) => Some(Vec::new()),
        (false, false) => None,
    };
    let preferred_worker_id =
        match parse_clearable(raw, "--preferred-worker-id", "--clear-preferred-worker")? {
            Some(Some(value)) => Some(Some(parse_worker_id(&value)?)),
            Some(None) => Some(None),
            None => None,
        };
    let preferred_role = match parse_clearable(raw, "--preferred-role", "--clear-preferred-role")? {
        Some(Some(value)) => Some(Some(parse_role_value(&value)?)),
        Some(None) => Some(None),
        None => None,
    };
    let preferred_executor_kind = match parse_clearable(
        raw,
        "--preferred-executor-kind",
        "--clear-preferred-executor-kind",
    )? {
        Some(Some(value)) => Some(Some(parse_executor_kind(&value)?)),
        Some(None) => Some(None),
        None => None,
    };
    Ok(TaskRoutingUpdate {
        required_capabilities,
        preferred_worker_id,
        preferred_role,
        preferred_executor_kind,
    })
}

/// Read one `<value flag>` / `<clear flag>` pair into the outer/inner option used for a
/// preference edit: `None` leaves it unchanged, `Some(None)` clears it.
fn parse_clearable(
    raw: &mut RawArgs,
    value_flag: &str,
    clear_flag: &str,
) -> Result<Option<Option<String>>, CliError> {
    let value = raw.single(value_flag)?;
    let clear = raw.flag(clear_flag);
    match (value, clear) {
        (Some(_), true) => Err(usage(format!(
            "{value_flag} and {clear_flag} cannot be combined"
        ))),
        (Some(value), false) => Ok(Some(Some(value))),
        (None, true) => Ok(Some(None)),
        (None, false) => Ok(None),
    }
}

/// Validate a replaced capability list: each name well-formed and within the list bound.
fn parse_capabilities(values: Vec<String>) -> Result<Vec<String>, CliError> {
    if values.len() > MAX_REQUIRED_CAPABILITIES {
        return Err(usage(format!(
            "--capability accepts at most {MAX_REQUIRED_CAPABILITIES} names, got {}",
            values.len()
        )));
    }
    for name in &values {
        if !is_capability_name(name) {
            return Err(usage(format!(
                "--capability must name a capability matching [a-z0-9][a-z0-9-]* (at most 32 \
                 characters), got {name:?}"
            )));
        }
    }
    Ok(values)
}

/// Validate a preferred Worker ID as a canonical `wkr_` identity.
fn parse_worker_id(raw: &str) -> Result<WorkerId, CliError> {
    let worker_id = WorkerId::new(raw);
    if !worker_id.is_canonical() {
        return Err(usage(format!(
            "--preferred-worker-id must be a canonical wkr_ identity, got {raw:?}"
        )));
    }
    Ok(worker_id)
}

/// Validate a preferred role token: a non-blank value the Hub stores verbatim.
fn parse_role_value(raw: &str) -> Result<String, CliError> {
    if raw.trim().is_empty() {
        return Err(usage(
            "--preferred-role must not be empty; use --clear-preferred-role to clear it",
        ));
    }
    Ok(raw.to_string())
}

/// Parse a JSON value flag (`--input`, `--expected-output`) into a `serde_json::Value`.
///
/// The value is a single JSON literal on the command line (for example `'{"path":"a"}'`);
/// a non-JSON token is a usage error rather than being silently treated as a string.
fn parse_json_value(
    raw: Option<String>,
    flag: &str,
) -> Result<Option<serde_json::Value>, CliError> {
    match raw {
        None => Ok(None),
        Some(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|error| usage(format!("{flag} must be a JSON value: {error}"))),
    }
}

/// Parse a `--status` filter into one of the five Task states.
fn parse_status(raw: &str) -> Result<TaskStatus, CliError> {
    TaskStatus::parse(raw).ok_or_else(|| {
        usage(format!(
            "--status must be held, queued, dispatched, finished, or cancelled, got {raw:?}"
        ))
    })
}

fn parse_cancel(scanner: &mut Scanner) -> Result<TasksCommand, CliError> {
    let mut raw = RawArgs::parse(scanner, "tasks cancel", flagsets::TASKS_CANCEL)?;
    let id = raw.positional("tasks cancel <id>")?;
    let idempotency_key = raw.single("--idempotency-key")?;
    let reason = raw.single("--reason")?;
    raw.finish("tasks cancel")?;
    Ok(TasksCommand::Cancel {
        id,
        idempotency_key,
        reason,
    })
}

fn parse_finish(scanner: &mut Scanner) -> Result<TasksCommand, CliError> {
    let mut raw = RawArgs::parse(scanner, "tasks finish", flagsets::TASKS_FINISH)?;
    let id = raw.positional("tasks finish <id>")?;
    let idempotency_key = raw.single("--idempotency-key")?;
    raw.finish("tasks finish")?;
    Ok(TasksCommand::Finish {
        id,
        idempotency_key,
    })
}

fn parse_take(scanner: &mut Scanner) -> Result<TasksCommand, CliError> {
    let mut raw = RawArgs::parse(scanner, "tasks take", flagsets::TASKS_TAKE)?;
    let id = raw.positional("tasks take <id>")?;
    let idempotency_key = raw.single("--idempotency-key")?;
    raw.finish("tasks take")?;
    Ok(TasksCommand::Take {
        id,
        idempotency_key,
    })
}
