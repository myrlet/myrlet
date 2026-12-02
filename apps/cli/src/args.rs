//! Hand-written argument parser (no external parser crate).
//!
//! Shared scanning primitives live here; each command domain (`tasks`, `workers`, `setup`,
//! `local`) parses its own flags so the grammar stays next to the behavior it selects.

use std::collections::{BTreeMap, BTreeSet};

use myrlet_protocol::{
    ExecutorKind, PermissionTier, TaskDefinition, TaskId, TaskStatus, TaskTreeDirection, WorkerId,
    WorkspaceId,
};

use crate::CliError;

mod local;
mod setup;
mod tasks;
mod workers;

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
    "--clear-prompt",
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
        workspace_id: Option<WorkspaceId>,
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
        workspace_id: Option<WorkspaceId>,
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
    WorkspacesList,
    WorkspacesShow {
        id: String,
    },
    WorkspacesAdd {
        id: String,
        name: String,
        prompt: Option<String>,
    },
    WorkspacesUpdate {
        id: String,
        name: Option<String>,
        prompt: Option<Option<String>>,
    },
    WorkspacesRemove {
        id: String,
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
    /// Read the Workspace and Worker prompts captured by this Task's claim.
    ContextShow {
        task_id: String,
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
        Some("workers") => workers::parse(scanner),
        Some("workspaces") => setup::parse_workspaces(scanner),
        Some("capabilities") => setup::parse_capabilities(scanner),
        Some("stats") => setup::parse_stats(scanner),
        Some("policy") => setup::parse_policy(scanner),
        Some("events") => setup::parse_events(scanner),
        Some("context") => local::parse_context(scanner),
        Some("result") => local::parse_result(scanner),
        Some("progress") => local::parse_progress(scanner),
        Some("done") => local::parse_done(scanner),
        Some(other) => Err(CliError::Usage(format!("unknown command {other:?}"))),
        None => Err(CliError::Usage("missing command".to_string())),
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

/// Parse a permission tier for `--permission-tier`.
pub fn parse_permission_tier(raw: &str) -> Result<PermissionTier, CliError> {
    PermissionTier::parse(raw).ok_or_else(|| {
        CliError::Usage(format!(
            "--permission-tier must be worker or owner, got {raw:?}"
        ))
    })
}
