//! Hand-written argument parser (no external parser crate).

use std::collections::{BTreeMap, BTreeSet};

use myrlet_protocol::{
    ExecutorKind, PermissionTier, TaskDefinition, TaskId, TaskStatus, TaskTreeDirection, WorkerId,
};

use crate::CliError;

mod tasks;

pub use tasks::TaskRoutingUpdate;

/// Default Hub base URL when `MYRLET_HUB_URL` is unset.
pub const DEFAULT_HUB_URL: &str = "http://127.0.0.1:4140";

/// Flags that take no value. Routing "clear" flags belong to `tasks update`.
const BOOLEAN_FLAGS: &[&str] = &[
    "--json",
    "--clear-capabilities",
    "--clear-preferred-worker",
    "--clear-preferred-role",
    "--clear-preferred-executor-kind",
];

/// Parsed command line: the global `--json` flag plus the selected command.
pub struct ParsedCli {
    pub json: bool,
    pub command: Command,
}

/// One CLI subcommand with its validated options.
///
/// Grouped by destination: Hub reads, Owner writes, and execution-local Worker commands.
pub enum Command {
    Help,
    TasksList {
        limit: Option<usize>,
        status: Option<TaskStatus>,
        parent_task_id: Option<TaskId>,
        category: Option<String>,
        claimed_worker_id: Option<WorkerId>,
        owner_worker_id: Option<WorkerId>,
        cursor: Option<String>,
    },
    TasksShow {
        id: String,
    },
    TasksTree {
        id: String,
        direction: TaskTreeDirection,
        max_depth: Option<u8>,
        limit: Option<usize>,
    },
    TasksActivity {
        id: String,
        after: Option<u64>,
        limit: Option<usize>,
    },
    TasksEligibility {
        id: String,
    },
    TasksSubmit {
        file: Option<String>,
        idempotency_key: Option<String>,
        definition: Option<Box<TaskDefinition>>,
    },
    TasksRetry {
        id: String,
        idempotency_key: Option<String>,
    },
    TasksImport {
        file: String,
        idempotency_key: Option<String>,
    },
    TasksUpdate {
        id: String,
        idempotency_key: Option<String>,
        dependencies: Option<Vec<String>>,
        title: Option<String>,
        prompt: Option<String>,
        routing: TaskRoutingUpdate,
        file: Option<String>,
    },
    TasksCancel {
        id: String,
        idempotency_key: Option<String>,
        reason: Option<String>,
    },
    TasksFinish {
        id: String,
        idempotency_key: Option<String>,
    },
    TasksTake {
        id: String,
        idempotency_key: Option<String>,
    },
    WorkersList,
    WorkersShow {
        id: String,
    },
    /// Operator bootstrap: issue a one-time pairing code.
    WorkersEnroll {
        ttl_seconds: Option<u64>,
        suggested_worker_id: Option<String>,
    },
    /// Read the Hub operations overview.
    Stats,
    /// Read the Hub-wide Worker approval policy.
    PolicyShow,
    /// Enable or disable automatic Worker approval.
    PolicySet {
        auto_approve: Option<bool>,
    },
    WorkersRotate {
        id: String,
    },
    WorkersRevoke {
        id: String,
    },
    WorkersApprove {
        id: String,
    },
    /// Set any present Worker attribute: permission tier, display name, or roles.
    WorkersUpdate {
        id: String,
        permission_tier: Option<PermissionTier>,
        name: Option<String>,
        roles: Option<Vec<String>>,
    },
    CapabilitiesList,
    CapabilitiesAdd {
        name: String,
        description: String,
    },
    CapabilitiesRemove {
        name: String,
    },
    EventsWatch {
        cursor: Option<u64>,
        limit: Option<usize>,
    },
    /// The Harness rewrote its Progress file: request one reconciliation.
    ProgressSync {
        task_id: String,
    },
    Done {
        task_id: String,
    },
    ResultCheck {
        task_id: String,
    },
    ResultSync {
        task_id: String,
    },
    ResultStatus {
        task_id: String,
    },
}

fn usage(message: impl Into<String>) -> CliError {
    CliError::Usage(message.into())
}

/// Parse the arguments after the executable name.
pub fn parse_args(args: &[String]) -> Result<ParsedCli, CliError> {
    let mut json = false;
    let mut tokens = Vec::with_capacity(args.len());
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            "--help" | "-h" => {
                return Ok(ParsedCli {
                    json,
                    command: Command::Help,
                })
            }
            _ => tokens.push(arg.clone()),
        }
    }
    let mut scanner = Scanner {
        tokens,
        position: 0,
    };
    Ok(ParsedCli {
        json,
        command: parse_command(&mut scanner)?,
    })
}

struct Scanner {
    tokens: Vec<String>,
    position: usize,
}

impl Scanner {
    fn take_token(&mut self) -> Option<String> {
        let token = self.tokens.get(self.position).cloned();
        if token.is_some() {
            self.position += 1;
        }
        token
    }

    fn value(&mut self, flag: &str) -> Result<String, CliError> {
        self.take_token()
            .ok_or_else(|| CliError::Usage(format!("{flag} requires a value")))
    }
}

#[derive(Default)]
struct RawArgs {
    positionals: Vec<String>,
    bools: BTreeSet<String>,
    values: BTreeMap<String, Vec<String>>,
}

impl RawArgs {
    fn parse(scanner: &mut Scanner) -> Result<Self, CliError> {
        let mut raw = Self::default();
        while let Some(token) = scanner.take_token() {
            if let Some(name) = token.strip_prefix("--") {
                let flag = format!("--{name}");
                if BOOLEAN_FLAGS.contains(&flag.as_str()) {
                    raw.bools.insert(flag);
                } else {
                    let value = scanner.value(&flag)?;
                    raw.values.entry(flag).or_default().push(value);
                }
            } else {
                raw.positionals.push(token);
            }
        }
        Ok(raw)
    }

    fn positional(&mut self, usage: &str) -> Result<String, CliError> {
        if self.positionals.is_empty() {
            return Err(CliError::Usage(format!("missing argument for {usage}")));
        }
        Ok(self.positionals.remove(0))
    }

    fn single(&mut self, flag: &str) -> Option<String> {
        self.values.remove(flag).and_then(|mut values| values.pop())
    }

    fn required(&mut self, flag: &str) -> Result<String, CliError> {
        self.single(flag)
            .ok_or_else(|| CliError::Usage(format!("missing required {flag}")))
    }

    fn list(&mut self, flag: &str) -> Vec<String> {
        self.values.remove(flag).unwrap_or_default()
    }

    fn present(&self, flag: &str) -> bool {
        self.values.contains_key(flag)
    }

    /// Consume a value-less flag, reporting whether it was present.
    fn flag(&mut self, flag: &str) -> bool {
        self.bools.remove(flag)
    }

    fn boolean(&mut self, flag: &str) -> Result<Option<bool>, CliError> {
        match self.single(flag) {
            None => Ok(None),
            Some(raw) => match raw.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "on" => Ok(Some(true)),
                "false" | "0" | "no" | "off" => Ok(Some(false)),
                _ => Err(CliError::Usage(format!(
                    "{flag} expects true or false, got {raw:?}"
                ))),
            },
        }
    }

    fn number<T: std::str::FromStr>(&mut self, flag: &str) -> Result<Option<T>, CliError> {
        match self.single(flag) {
            None => Ok(None),
            Some(raw) => raw
                .parse()
                .map(Some)
                .map_err(|_| CliError::Usage(format!("{flag} expects a number, got {raw:?}"))),
        }
    }

    fn finish(&self, command: &str) -> Result<(), CliError> {
        if let Some(extra) = self.positionals.first() {
            return Err(CliError::Usage(format!(
                "unexpected argument {extra:?} for {command}"
            )));
        }
        if let Some(flag) = self
            .values
            .keys()
            .next()
            .or_else(|| self.bools.iter().next())
        {
            return Err(CliError::Usage(format!(
                "unexpected argument {flag:?} for {command}"
            )));
        }
        Ok(())
    }
}

fn parse_command(scanner: &mut Scanner) -> Result<Command, CliError> {
    match scanner.take_token().as_deref() {
        Some("tasks") => tasks::parse(scanner),
        Some("workers") => parse_workers(scanner),
        Some("capabilities") => parse_capabilities(scanner),
        Some("stats") => {
            RawArgs::parse(scanner)?.finish("stats")?;
            Ok(Command::Stats)
        }
        Some("policy") => parse_policy(scanner),
        Some("events") => parse_events(scanner),
        Some("progress") => parse_progress(scanner),
        Some("done") => {
            let mut raw = RawArgs::parse(scanner)?;
            let task_id = raw.positional("done <task-id>")?;
            raw.finish("done")?;
            Ok(Command::Done { task_id })
        }
        Some("result") => parse_result(scanner),
        Some(other) => Err(CliError::Usage(format!("unknown command {other:?}"))),
        None => Err(CliError::Usage("missing command".to_string())),
    }
}

fn parse_workers(scanner: &mut Scanner) -> Result<Command, CliError> {
    match scanner.take_token().as_deref() {
        Some("list") => {
            RawArgs::parse(scanner)?.finish("workers list")?;
            Ok(Command::WorkersList)
        }
        Some("show") => {
            let mut raw = RawArgs::parse(scanner)?;
            let id = raw.positional("workers show <id>")?;
            raw.finish("workers show")?;
            Ok(Command::WorkersShow { id })
        }
        Some("enroll") => {
            let mut raw = RawArgs::parse(scanner)?;
            let ttl_seconds = raw.number::<u64>("--ttl-seconds")?;
            let suggested_worker_id = raw.single("--suggested-worker-id");
            raw.finish("workers enroll")?;
            Ok(Command::WorkersEnroll {
                ttl_seconds,
                suggested_worker_id,
            })
        }
        Some("rotate") => {
            let mut raw = RawArgs::parse(scanner)?;
            let id = raw.positional("workers rotate <id>")?;
            raw.finish("workers rotate")?;
            Ok(Command::WorkersRotate { id })
        }
        Some("revoke") => {
            let mut raw = RawArgs::parse(scanner)?;
            let id = raw.positional("workers revoke <id>")?;
            raw.finish("workers revoke")?;
            Ok(Command::WorkersRevoke { id })
        }
        Some("approve") => {
            let mut raw = RawArgs::parse(scanner)?;
            let id = raw.positional("workers approve <id>")?;
            raw.finish("workers approve")?;
            Ok(Command::WorkersApprove { id })
        }
        Some("update") => parse_workers_update(scanner),
        Some(other) => Err(CliError::Usage(format!(
            "unknown workers command {other:?}"
        ))),
        None => Err(CliError::Usage("workers requires a command".to_string())),
    }
}

/// `workers update <id> [--permission-tier worker|owner] [--name <n>] [--role <r>]...`.
///
/// Any present attribute is written; an omitted one keeps its stored value.
fn parse_workers_update(scanner: &mut Scanner) -> Result<Command, CliError> {
    let mut raw = RawArgs::parse(scanner)?;
    let id = raw.positional("workers update <id>")?;
    let permission_tier = raw
        .single("--permission-tier")
        .map(|tier| crate::commands::parse_permission_tier(&tier))
        .transpose()?;
    let name = raw.single("--name");
    let roles = raw.present("--role").then(|| raw.list("--role"));
    raw.finish("workers update")?;
    if permission_tier.is_none() && name.is_none() && roles.is_none() {
        return Err(usage(
            "workers update requires --permission-tier, --name, and/or --role",
        ));
    }
    Ok(Command::WorkersUpdate {
        id,
        permission_tier,
        name,
        roles,
    })
}

/// `capabilities list` or `capabilities add|remove`.
fn parse_capabilities(scanner: &mut Scanner) -> Result<Command, CliError> {
    match scanner.take_token().as_deref() {
        Some("list") => {
            RawArgs::parse(scanner)?.finish("capabilities list")?;
            Ok(Command::CapabilitiesList)
        }
        Some("add") => {
            let mut raw = RawArgs::parse(scanner)?;
            let name = raw.positional("capabilities add <name>")?;
            let description = raw.required("--description")?;
            raw.finish("capabilities add")?;
            Ok(Command::CapabilitiesAdd { name, description })
        }
        Some("remove") => {
            let mut raw = RawArgs::parse(scanner)?;
            let name = raw.positional("capabilities remove <name>")?;
            raw.finish("capabilities remove")?;
            Ok(Command::CapabilitiesRemove { name })
        }
        Some(other) => Err(CliError::Usage(format!(
            "unknown capabilities command {other:?}"
        ))),
        None => Err(CliError::Usage(
            "capabilities requires list, add, or remove".to_string(),
        )),
    }
}

/// `policy show` or `policy set [--auto-approve <bool>]`.
fn parse_policy(scanner: &mut Scanner) -> Result<Command, CliError> {
    match scanner.take_token().as_deref() {
        Some("show") => {
            RawArgs::parse(scanner)?.finish("policy show")?;
            Ok(Command::PolicyShow)
        }
        Some("set") => {
            let mut raw = RawArgs::parse(scanner)?;
            let auto_approve = raw.boolean("--auto-approve")?;
            raw.finish("policy set")?;
            if auto_approve.is_none() {
                return Err(usage("policy set requires --auto-approve"));
            }
            Ok(Command::PolicySet { auto_approve })
        }
        Some(other) => Err(CliError::Usage(format!("unknown policy command {other:?}"))),
        None => Err(CliError::Usage("policy requires show or set".to_string())),
    }
}

fn parse_events(scanner: &mut Scanner) -> Result<Command, CliError> {
    match scanner.take_token().as_deref() {
        Some("watch") => {
            let mut raw = RawArgs::parse(scanner)?;
            let cursor = raw.number::<u64>("--cursor")?;
            let limit = raw.number::<usize>("--limit")?;
            raw.finish("events watch")?;
            Ok(Command::EventsWatch { cursor, limit })
        }
        Some(other) => Err(CliError::Usage(format!("unknown events command {other:?}"))),
        None => Err(CliError::Usage("events requires a command".to_string())),
    }
}

/// `progress sync <task-id>`; the CLI supplies neither a path nor a report body.
fn parse_progress(scanner: &mut Scanner) -> Result<Command, CliError> {
    match scanner.take_token().as_deref() {
        Some("sync") => {
            let mut raw = RawArgs::parse(scanner)?;
            let task_id = raw.positional("progress sync <task-id>")?;
            raw.finish("progress sync")?;
            Ok(Command::ProgressSync { task_id })
        }
        Some(other) => Err(usage(format!("unknown progress command {other:?}"))),
        None => Err(usage("progress requires a command")),
    }
}

/// `result check|sync|status <task-id>`; every operation names its Task.
fn parse_result(scanner: &mut Scanner) -> Result<Command, CliError> {
    let operation = scanner
        .take_token()
        .ok_or_else(|| usage("result requires check, sync, or status"))?;
    let mut raw = RawArgs::parse(scanner)?;
    let task_id = raw.positional("result <operation> <task-id>")?;
    raw.finish(&format!("result {operation}"))?;
    match operation.as_str() {
        "check" => Ok(Command::ResultCheck { task_id }),
        "sync" => Ok(Command::ResultSync { task_id }),
        "status" => Ok(Command::ResultStatus { task_id }),
        other => Err(usage(format!("unknown result command {other:?}"))),
    }
}

/// Parse an Executor kind for `--preferred-executor-kind`.
pub fn parse_executor_kind(raw: &str) -> Result<ExecutorKind, CliError> {
    ExecutorKind::parse(raw).ok_or_else(|| {
        CliError::Usage(format!(
            "--preferred-executor-kind must be claude, codex, pi, or process, got {raw:?}"
        ))
    })
}
