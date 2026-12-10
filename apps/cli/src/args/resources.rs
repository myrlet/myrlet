//! Parser for the resource-management commands: `list`, `show`, `create`, `update`,
//! `delete`, `stats`, and `watch`.
//!
//! Each command accepts one typed target; a command/target pair that does not exist is a
//! usage error that names the accepted targets.

use protocol::{SpaceId, TaskId, WorkerId};

use super::{
    capability_name, classify, flagsets, parse_permission_tier, prompt_id, require_local, space_id,
    take_target, task_target, unknown_choice, unsupported, usage, worker_id, Command,
    CreateCommand, DeleteCommand, DownloadCommand, ListCommand, RawArgs, Resource, Scanner,
    ShowCommand, UpdateCommand,
};
use crate::CliError;

const KINDS: &[&str] = &[
    "tasks",
    "workers",
    "spaces",
    "prompts",
    "capabilities",
    "devices",
];

pub(super) fn parse_list(scanner: &mut Scanner) -> Result<Command, CliError> {
    let kind = take_target(
        scanner,
        "list requires one of tasks, workers, spaces, prompts, capabilities, or devices",
    )?;
    let list = match kind.as_str() {
        "tasks" => parse_list_tasks(scanner)?,
        "workers" => unit(scanner, "list workers", ListCommand::Workers)?,
        "spaces" => unit(scanner, "list spaces", ListCommand::Spaces)?,
        "prompts" => unit(scanner, "list prompts", ListCommand::Prompts)?,
        "capabilities" => unit(scanner, "list capabilities", ListCommand::Capabilities)?,
        "devices" => {
            let mut raw = RawArgs::parse(scanner, "list devices", flagsets::LOCAL_SWITCH)?;
            let local = raw.flag("--local");
            raw.finish("list devices")?;
            ListCommand::Devices { local }
        }
        other => return Err(unknown_choice("list kind", other, KINDS)),
    };
    Ok(Command::List(list))
}

/// A `list` kind that accepts no flags.
fn unit(scanner: &mut Scanner, command: &str, list: ListCommand) -> Result<ListCommand, CliError> {
    RawArgs::parse(scanner, command, &[])?.finish(command)?;
    Ok(list)
}

fn parse_list_tasks(scanner: &mut Scanner) -> Result<ListCommand, CliError> {
    let mut raw = RawArgs::parse(scanner, "list tasks", flagsets::LIST_TASKS)?;
    let limit = raw.number::<usize>("--limit")?;
    let status = raw
        .single("--status")?
        .as_deref()
        .map(parse_status)
        .transpose()?;
    let parent_task_id = raw.single("--parent-task-id")?.map(TaskId::new);
    let space_id = raw.single("--space")?.map(SpaceId::new);
    let claimed_worker_id = raw.single("--claimed-worker-id")?.map(WorkerId::new);
    let owner_worker_id = raw.single("--owner-worker-id")?.map(WorkerId::new);
    let cursor = raw.single("--cursor")?;
    raw.finish("list tasks")?;
    Ok(ListCommand::Tasks {
        limit,
        status,
        parent_task_id,
        space_id,
        claimed_worker_id,
        owner_worker_id,
        cursor,
    })
}

fn parse_status(raw: &str) -> Result<protocol::TaskStatus, CliError> {
    protocol::TaskStatus::parse(raw).ok_or_else(|| {
        usage(format!(
            "--status must be draft, held, queued, dispatched, finished, or cancelled, got {raw:?}"
        ))
    })
}

pub(super) fn parse_show(scanner: &mut Scanner) -> Result<Command, CliError> {
    let target = take_target(
        scanner,
        "show requires a target: <task-id>, worker:, space:, prompt:, or policy",
    )?;
    let raw = RawArgs::parse(scanner, "show", &[])?;
    raw.finish("show")?;
    let show = match classify(&target) {
        Resource::Task(id) => ShowCommand::Task { id: id.to_string() },
        Resource::Worker(id) => ShowCommand::Worker { id: worker_id(id)? },
        Resource::Space(id) => ShowCommand::Space { id: space_id(id)? },
        Resource::Prompt(id) => ShowCommand::Prompt { id: prompt_id(id)? },
        Resource::Policy => ShowCommand::Policy,
        other => {
            return Err(unsupported(
                "show",
                other.label(),
                "a bare <task-id>, worker:<id>, space:<id>, prompt:<scope>, or policy",
            ))
        }
    };
    Ok(Command::Show(show))
}

/// `download <task-id> <artifact-id> --output <path>`.
pub(super) fn parse_download(scanner: &mut Scanner) -> Result<Command, CliError> {
    let target = take_target(
        scanner,
        "download requires a bare <task-id> and <artifact-id>",
    )?;
    let task_id = task_target(&target)?;
    let mut raw = RawArgs::parse(scanner, "download", flagsets::DOWNLOAD)?;
    let artifact_id = raw.positional("download <task-id> <artifact-id> --output <path>")?;
    let output = raw.required("--output")?;
    raw.finish("download")?;
    if output.is_empty() {
        return Err(usage("--output must not be empty"));
    }
    Ok(Command::Download(DownloadCommand {
        task_id,
        artifact_id,
        output,
    }))
}

pub(super) fn parse_create(scanner: &mut Scanner) -> Result<Command, CliError> {
    let target = take_target(
        scanner,
        "create requires a target: task, space:<id>, capability:<name>, webtoken, or password",
    )?;
    if target == "task" {
        return parse_create_task(scanner).map(Command::Create);
    }
    let create = match classify(&target) {
        Resource::Space(id) => {
            let mut raw = RawArgs::parse(scanner, "create space", flagsets::SPACE_NAME)?;
            let id = space_id(id)?;
            let name = raw.required("--name")?;
            raw.finish("create space")?;
            CreateCommand::Space { id, name }
        }
        Resource::Capability(name) => {
            let mut raw = RawArgs::parse(scanner, "create capability", flagsets::CAPABILITY_ADD)?;
            let name = capability_name(name)?;
            let description = raw.required("--description")?;
            raw.finish("create capability")?;
            CreateCommand::Capability { name, description }
        }
        Resource::WebToken => {
            local_only(scanner, "create webtoken")?;
            CreateCommand::WebToken
        }
        Resource::Password => {
            local_only(scanner, "create password")?;
            CreateCommand::Password
        }
        Resource::Prompt(_) => {
            return Err(usage(
                "a scope's Prompt slot already exists with the scope; use `update prompt:<scope> \
                 --file <path>` to create or replace it",
            ))
        }
        other => {
            return Err(unsupported(
                "create",
                other.label(),
                "task, space:<id>, capability:<name>, webtoken, or password",
            ))
        }
    };
    Ok(Command::Create(create))
}

/// Parse a command that is only valid as a Hub-local Root operation.
fn local_only(scanner: &mut Scanner, command: &str) -> Result<(), CliError> {
    let mut raw = RawArgs::parse(scanner, command, flagsets::LOCAL_SWITCH)?;
    let local = raw.flag("--local");
    raw.finish(command)?;
    if local {
        return Ok(());
    }
    Err(require_local(command))
}

/// `create task [--title <t>] [--prompt <p>] [--space <id>] [--repeat]`: a draft Task.
fn parse_create_task(scanner: &mut Scanner) -> Result<CreateCommand, CliError> {
    let mut raw = RawArgs::parse(scanner, "create task", flagsets::CREATE_TASK)?;
    let idempotency_key = raw.single("--idempotency-key")?;
    let title = raw.required("--title")?;
    let prompt = raw.single("--prompt")?;
    let space_id = raw.single("--space")?.map(SpaceId::new);
    let repeat = raw.flag("--repeat");
    raw.finish("create task")?;
    Ok(CreateCommand::Task {
        idempotency_key,
        title,
        prompt,
        space_id,
        repeat,
    })
}

pub(super) fn parse_update(scanner: &mut Scanner) -> Result<Command, CliError> {
    let target = take_target(
        scanner,
        "update requires a target: <task-id>, worker:, space:, prompt:, or policy",
    )?;
    let update = match classify(&target) {
        Resource::Task(id) => super::tasks::parse_update(scanner, id.to_string())?,
        Resource::Worker(id) => parse_update_worker(scanner, worker_id(id)?)?,
        Resource::Space(id) => {
            let mut raw = RawArgs::parse(scanner, "update space", flagsets::SPACE_NAME)?;
            let id = space_id(id)?;
            let name = raw.single("--name")?;
            raw.finish("update space")?;
            let name = name.ok_or_else(|| usage("update space:<id> requires --name"))?;
            UpdateCommand::Space { id, name }
        }
        Resource::Prompt(id) => {
            let mut raw = RawArgs::parse(scanner, "update prompt", flagsets::UPDATE_PROMPT)?;
            let id = prompt_id(id)?;
            let file = raw.required("--file")?;
            raw.finish("update prompt")?;
            UpdateCommand::Prompt { id, file }
        }
        Resource::Policy => {
            let mut raw = RawArgs::parse(scanner, "update policy", flagsets::UPDATE_POLICY)?;
            let auto_approve = raw.boolean("--auto-approve")?;
            raw.finish("update policy")?;
            let auto_approve =
                auto_approve.ok_or_else(|| usage("update policy requires --auto-approve"))?;
            UpdateCommand::Policy { auto_approve }
        }
        other => {
            return Err(unsupported(
                "update",
                other.label(),
                "a bare <task-id>, worker:<id>, space:<id>, prompt:<scope>, or policy",
            ))
        }
    };
    Ok(Command::Update(update))
}

fn parse_update_worker(scanner: &mut Scanner, id: String) -> Result<UpdateCommand, CliError> {
    let mut raw = RawArgs::parse(scanner, "update worker", flagsets::UPDATE_WORKER)?;
    let permission_tier = raw
        .single("--permission-tier")?
        .map(|tier| parse_permission_tier(&tier))
        .transpose()?;
    let name = raw.single("--name")?;
    let roles = raw.present("--role").then(|| raw.list("--role"));
    raw.finish("update worker")?;
    if permission_tier.is_none() && name.is_none() && roles.is_none() {
        return Err(usage(
            "update worker requires --permission-tier, --name, and/or --role",
        ));
    }
    Ok(UpdateCommand::Worker {
        id,
        permission_tier,
        name,
        roles,
    })
}

pub(super) fn parse_delete(scanner: &mut Scanner) -> Result<Command, CliError> {
    let target = take_target(
        scanner,
        "delete requires a target: space:<id>, prompt:<scope>, or capability:<name>",
    )?;
    let raw = RawArgs::parse(scanner, "delete", &[])?;
    raw.finish("delete")?;
    let delete = match classify(&target) {
        Resource::Space(id) => DeleteCommand::Space { id: space_id(id)? },
        Resource::Prompt(id) => DeleteCommand::Prompt { id: prompt_id(id)? },
        Resource::Capability(name) => DeleteCommand::Capability {
            name: capability_name(name)?,
        },
        other => {
            return Err(unsupported(
                "delete",
                other.label(),
                "space:<id>, prompt:<scope>, or capability:<name>",
            ))
        }
    };
    Ok(Command::Delete(delete))
}

pub(super) fn parse_stats(scanner: &mut Scanner) -> Result<super::Command, CliError> {
    RawArgs::parse(scanner, "stats", &[])?.finish("stats")?;
    Ok(super::Command::Stats)
}

pub(super) fn parse_watch(scanner: &mut Scanner) -> Result<super::Command, CliError> {
    let mut raw = RawArgs::parse(scanner, "watch", flagsets::WATCH)?;
    let cursor = raw.number::<u64>("--cursor")?;
    let limit = raw.number::<usize>("--limit")?;
    let timeout = raw.number::<u64>("--timeout")?;
    let targets = raw.positionals();
    raw.finish("watch")?;
    if targets.is_empty() {
        if timeout.is_some() {
            return Err(usage(
                "watch --timeout requires at least one <task-id> target",
            ));
        }
        return Ok(super::Command::Watch {
            cursor,
            limit,
            targets,
            timeout_seconds: None,
        });
    }
    if cursor.is_some() || limit.is_some() {
        return Err(usage(
            "watch --cursor and --limit apply only to the no-target event stream; targeted \
             watch waits for the named Tasks",
        ));
    }
    validate_targets(&targets)?;
    if let Some(seconds) = timeout {
        if !(1..=MAX_WATCH_TIMEOUT_SECONDS).contains(&seconds) {
            return Err(usage(format!(
                "--timeout must be between 1 and {MAX_WATCH_TIMEOUT_SECONDS} seconds, \
                 got {seconds}"
            )));
        }
    }
    Ok(super::Command::Watch {
        cursor,
        limit,
        targets,
        timeout_seconds: timeout,
    })
}

/// Upper bound on `watch --timeout`, so deadline arithmetic stays bounded.
const MAX_WATCH_TIMEOUT_SECONDS: u64 = 86_400;

/// A targeted wait accepts only distinct bare Task IDs, in argument order.
fn validate_targets(targets: &[String]) -> Result<(), CliError> {
    for (index, target) in targets.iter().enumerate() {
        if !matches!(classify(target), Resource::Task(_)) {
            return Err(usage(format!(
                "watch accepts bare <task-id> targets, got a {} target {target:?}",
                classify(target).label()
            )));
        }
        if targets[..index].iter().any(|earlier| earlier == target) {
            return Err(usage(format!(
                "watch target {target:?} is listed more than once"
            )));
        }
    }
    Ok(())
}
