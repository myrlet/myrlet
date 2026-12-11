//! Parser for the task-coordination commands: `submit`, `import`, `retry`, `cancel`,
//! `finish`, `take`, `tree`, `activity`, `eligibility`, and `update <task-id>`.

use protocol::{
    is_capability_name, ExecutorKind, SpaceId, TaskDefinition, TaskExecution, TaskId, TaskRouting,
    TaskTreeDirection, WorkerId, MAX_REQUIRED_CAPABILITIES,
};

use crate::CliError;

use super::{
    flagsets, parse_completion_policy, parse_executor_kind, take_target, task_target, usage,
    Command, RawArgs, Scanner, TasksCommand, UpdateCommand,
};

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

/// Consume the bare `<task-id>` target every task-coordination command shares.
fn task_id(scanner: &mut Scanner, command: &str) -> Result<String, CliError> {
    let target = take_target(scanner, &format!("{command} requires a bare <task-id>"))?;
    task_target(&target)
}

pub(super) fn parse_tree(scanner: &mut Scanner) -> Result<Command, CliError> {
    let id = task_id(scanner, "tree")?;
    let mut raw = RawArgs::parse(scanner, "tree", flagsets::TREE)?;
    let direction = match raw.single("--direction")?.as_deref() {
        None | Some("descendants") => TaskTreeDirection::Descendants,
        Some("ancestors") => TaskTreeDirection::Ancestors,
        Some(other) => return Err(usage(format!("invalid --direction {other:?}"))),
    };
    let max_depth = raw.number::<u8>("--max-depth")?;
    let limit = raw.number::<usize>("--limit")?;
    raw.finish("tree")?;
    Ok(Command::Tasks(TasksCommand::Tree {
        id,
        direction,
        max_depth,
        limit,
    }))
}

pub(super) fn parse_activity(scanner: &mut Scanner) -> Result<Command, CliError> {
    let id = task_id(scanner, "activity")?;
    let mut raw = RawArgs::parse(scanner, "activity", flagsets::ACTIVITY)?;
    let after = raw.number::<u64>("--after")?;
    let limit = raw.number::<usize>("--limit")?;
    raw.finish("activity")?;
    Ok(Command::Tasks(TasksCommand::Activity { id, after, limit }))
}

pub(super) fn parse_eligibility(scanner: &mut Scanner) -> Result<Command, CliError> {
    let id = task_id(scanner, "eligibility")?;
    RawArgs::parse(scanner, "eligibility", &[])?.finish("eligibility")?;
    Ok(Command::Tasks(TasksCommand::Eligibility { id }))
}

/// `submit --file <def.json>` or inline `--title/--prompt` flags.
pub(super) fn parse_submit(scanner: &mut Scanner) -> Result<Command, CliError> {
    let mut raw = RawArgs::parse(scanner, "submit", flagsets::SUBMIT)?;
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
                space_id: raw
                    .single("--space")?
                    .map(SpaceId::new)
                    .unwrap_or_else(protocol::default_space_id),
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
                    completion_policy: raw
                        .single("--completion-policy")?
                        .map(|policy| parse_completion_policy(&policy))
                        .transpose()?
                        .unwrap_or_default(),
                    parameters: serde_json::Map::new(),
                },
                repeat: false,
                metadata: serde_json::Map::new(),
            })),
        ),
        (Some(_), ..) => return Err(usage("--file cannot be combined with --title/--prompt")),
        (None, None, None) => return Err(usage("submit requires --file or --title and --prompt")),
        _ => return Err(usage("submit requires both --title and --prompt")),
    };
    raw.finish("submit")?;
    Ok(Command::Tasks(TasksCommand::Submit {
        file,
        idempotency_key,
        definition,
    }))
}

pub(super) fn parse_import(scanner: &mut Scanner) -> Result<Command, CliError> {
    let mut raw = RawArgs::parse(scanner, "import", flagsets::IMPORT)?;
    let target = raw.optional_positional();
    if target.as_deref() == Some("worker") {
        if raw.present("--idempotency-key") {
            return Err(usage("import worker does not accept --idempotency-key"));
        }
        let file = raw.single("--file")?;
        let stdin = raw.flag("--stdin");
        match (file.as_ref(), stdin) {
            (Some(_), true) => return Err(usage("--file and --stdin cannot be combined")),
            (None, false) => return Err(usage("import worker requires --file or --stdin")),
            _ => {}
        }
        raw.finish("import worker")?;
        return Ok(Command::ImportWorker { file, stdin });
    }
    if let Some(target) = target {
        return Err(usage(format!(
            "unknown import target {target:?}; expected worker for a credential import"
        )));
    }
    if raw.flag("--stdin") {
        return Err(usage("--stdin is only valid for import worker"));
    }
    let file = raw.required("--file")?;
    let idempotency_key = raw.single("--idempotency-key")?;
    raw.finish("import")?;
    Ok(Command::Tasks(TasksCommand::Import {
        file,
        idempotency_key,
    }))
}

/// `update <task-id> [options]`; the target has already been consumed by the caller.
pub(super) fn parse_update(scanner: &mut Scanner, id: String) -> Result<UpdateCommand, CliError> {
    let mut raw = RawArgs::parse(scanner, "update task", flagsets::UPDATE_TASK)?;
    let idempotency_key = raw.single("--idempotency-key")?;
    let dependencies = if raw.present("--depends-on") {
        Some(raw.list("--depends-on"))
    } else {
        None
    };
    let title = raw.single("--title")?;
    let prompt = raw.single("--prompt")?;
    let space_id = raw.single("--space")?.map(SpaceId::new);
    let routing = parse_routing_update(&mut raw)?;
    let completion_policy = raw
        .single("--completion-policy")?
        .map(|policy| parse_completion_policy(&policy))
        .transpose()?;
    let file = raw.single("--file")?;
    raw.finish("update task")?;
    if dependencies.is_none()
        && title.is_none()
        && prompt.is_none()
        && space_id.is_none()
        && routing.is_empty()
        && completion_policy.is_none()
        && file.is_none()
    {
        return Err(usage(
            "update <task-id> requires at least one of --title, --prompt, --space, \
             --depends-on, --completion-policy, --file, or a routing flag (see `myrlet --help`)",
        ));
    }
    Ok(UpdateCommand::Task {
        id,
        idempotency_key,
        dependencies,
        space_id,
        title,
        prompt,
        routing,
        completion_policy,
        file,
    })
}

/// Parse every routing flag for `update <task-id>`, resolving "replace" vs "clear" conflicts.
fn parse_routing_update(raw: &mut RawArgs) -> Result<TaskRoutingUpdate, CliError> {
    let required_capabilities = match (
        raw.present("--capability"),
        raw.flag("--clear-capabilities"),
    ) {
        (true, true) => {
            return Err(usage(
                "--capability and --clear-capabilities cannot be combined",
            ))
        }
        (true, false) => Some(parse_capabilities(raw.list("--capability"))?),
        (false, true) => Some(Vec::new()),
        (false, false) => None,
    };
    Ok(TaskRoutingUpdate {
        required_capabilities,
        preferred_worker_id: parse_clearable(
            raw,
            "--preferred-worker-id",
            "--clear-preferred-worker",
            parse_worker_id,
        )?,
        preferred_role: parse_clearable(
            raw,
            "--preferred-role",
            "--clear-preferred-role",
            parse_role_value,
        )?,
        preferred_executor_kind: parse_clearable(
            raw,
            "--preferred-executor-kind",
            "--clear-preferred-executor-kind",
            parse_executor_kind,
        )?,
    })
}

/// Read one `<value flag>` / `<clear flag>` pair: `None` leaves it unchanged, `Some(None)`
/// clears it.
fn parse_clearable<T>(
    raw: &mut RawArgs,
    value_flag: &str,
    clear_flag: &str,
    parse: impl FnOnce(&str) -> Result<T, CliError>,
) -> Result<Option<Option<T>>, CliError> {
    match (raw.single(value_flag)?, raw.flag(clear_flag)) {
        (Some(_), true) => Err(usage(format!(
            "{value_flag} and {clear_flag} cannot be combined"
        ))),
        (Some(value), false) => Ok(Some(Some(parse(&value)?))),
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
    if let Some(name) = values.iter().find(|name| !is_capability_name(name)) {
        return Err(usage(format!(
            "--capability must name a capability matching [a-z0-9][a-z0-9-]* (at most 32 \
             characters), got {name:?}"
        )));
    }
    Ok(values)
}

/// Validate a preferred Worker ID as a canonical identity.
fn parse_worker_id(raw: &str) -> Result<WorkerId, CliError> {
    let worker_id = WorkerId::new(raw);
    if !worker_id.is_canonical() {
        return Err(usage(format!(
            "--preferred-worker-id must be a canonical Worker ID, got {raw:?}"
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

/// Define a Task command that takes a bare `<task-id>` and only `--idempotency-key`.
macro_rules! idempotent_task_command {
    ($( $parse:ident: $word:literal => $variant:ident ),* $(,)?) => {
        $(
            pub(super) fn $parse(scanner: &mut Scanner) -> Result<Command, CliError> {
                let id = task_id(scanner, $word)?;
                let mut raw = RawArgs::parse(scanner, $word, flagsets::IDEMPOTENCY_KEY)?;
                let idempotency_key = raw.single("--idempotency-key")?;
                raw.finish($word)?;
                Ok(Command::Tasks(TasksCommand::$variant {
                    id,
                    idempotency_key,
                }))
            }
        )*
    };
}

idempotent_task_command! {
    parse_retry: "retry" => Retry,
    parse_trigger: "trigger" => Trigger,
    parse_finish: "finish" => Finish,
    parse_take: "take" => Take,
}

pub(super) fn parse_cancel(scanner: &mut Scanner) -> Result<Command, CliError> {
    let id = task_id(scanner, "cancel")?;
    let mut raw = RawArgs::parse(scanner, "cancel", flagsets::CANCEL)?;
    let idempotency_key = raw.single("--idempotency-key")?;
    let reason = raw.single("--reason")?;
    raw.finish("cancel")?;
    Ok(Command::Tasks(TasksCommand::Cancel {
        id,
        idempotency_key,
        reason,
    }))
}
