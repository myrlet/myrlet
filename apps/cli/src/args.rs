//! Hand-written argument parser (no external parser crate).
//!
//! Shared scanning primitives live here; each command domain (`tasks`, `workers`, `setup`,
//! `local`) parses its own flags so the grammar stays next to the behavior it selects.

use myrlet_protocol::{
    ExecutorKind, PermissionTier, TaskDefinition, TaskId, TaskStatus, TaskTreeDirection, WorkerId,
    WorkspaceId,
};

use crate::CliError;

mod flags;
mod flagsets;
mod local;
mod setup;
mod tasks;
mod workers;

use flags::suggest;
pub(crate) use flags::RawArgs;

pub use tasks::TaskRoutingUpdate;

/// Default Hub base URL when `MYRLET_HUB_URL` is unset.
pub const DEFAULT_HUB_URL: &str = "http://127.0.0.1:4140";

/// Top-level command names, used only to suggest a likely typo.
const TOP_LEVEL_COMMANDS: &[&str] = &[
    "tasks",
    "workers",
    "workspaces",
    "prompts",
    "skills",
    "bindings",
    "capabilities",
    "stats",
    "policy",
    "events",
    "context",
    "result",
    "progress",
    "done",
    "deliverable",
];

/// A parse failure plus the `--json` choice observed so far.
///
/// Parsing can fail before the global flag is reached, so the error path reports the
/// flag it can see and falls back to the raw invocation.
pub struct ParseFailure {
    pub error: CliError,
    pub json: bool,
}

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
    Tasks(TasksCommand),
    Workers(WorkersCommand),
    Setup(SetupCommand),
    Local(myrlet_protocol::LocalCommand),
}

/// Hub Task reads and Owner coordination writes.
pub enum TasksCommand {
    List {
        limit: Option<usize>,
        status: Option<TaskStatus>,
        parent_task_id: Option<TaskId>,
        workspace_id: Option<WorkspaceId>,
        claimed_worker_id: Option<WorkerId>,
        owner_worker_id: Option<WorkerId>,
        cursor: Option<String>,
    },
    Show {
        id: String,
    },
    Tree {
        id: String,
        direction: TaskTreeDirection,
        max_depth: Option<u8>,
        limit: Option<usize>,
    },
    Activity {
        id: String,
        after: Option<u64>,
        limit: Option<usize>,
    },
    Eligibility {
        id: String,
    },
    Submit {
        file: Option<String>,
        idempotency_key: Option<String>,
        definition: Option<Box<TaskDefinition>>,
    },
    Retry {
        id: String,
        idempotency_key: Option<String>,
    },
    Import {
        file: String,
        idempotency_key: Option<String>,
    },
    Update {
        id: String,
        idempotency_key: Option<String>,
        dependencies: Option<Vec<String>>,
        workspace_id: Option<WorkspaceId>,
        title: Option<String>,
        prompt: Option<String>,
        routing: TaskRoutingUpdate,
        file: Option<String>,
    },
    Cancel {
        id: String,
        idempotency_key: Option<String>,
        reason: Option<String>,
    },
    Finish {
        id: String,
        idempotency_key: Option<String>,
    },
    Take {
        id: String,
        idempotency_key: Option<String>,
    },
}

impl TasksCommand {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::List { .. } => "tasks list",
            Self::Show { .. } => "tasks show",
            Self::Tree { .. } => "tasks tree",
            Self::Activity { .. } => "tasks activity",
            Self::Eligibility { .. } => "tasks eligibility",
            Self::Submit { .. } => "tasks submit",
            Self::Retry { .. } => "tasks retry",
            Self::Import { .. } => "tasks import",
            Self::Update { .. } => "tasks update",
            Self::Cancel { .. } => "tasks cancel",
            Self::Finish { .. } => "tasks finish",
            Self::Take { .. } => "tasks take",
        }
    }

    pub(crate) fn requires_admin(&self) -> bool {
        false
    }
}

/// Worker enrollment and fleet administration.
pub enum WorkersCommand {
    List,
    Show {
        id: String,
    },
    /// Operator bootstrap: issue a one-time pairing code.
    Enroll {
        ttl_seconds: Option<u64>,
        suggested_worker_id: Option<String>,
    },
    Rotate {
        id: String,
    },
    Revoke {
        id: String,
    },
    Approve {
        id: String,
    },
    /// Set any present Worker attribute: permission tier, display name, or roles.
    Update {
        id: String,
        permission_tier: Option<PermissionTier>,
        name: Option<String>,
        roles: Option<Vec<String>>,
    },
}

impl WorkersCommand {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::List => "workers list",
            Self::Show { .. } => "workers show",
            Self::Enroll { .. } => "workers enroll",
            Self::Rotate { .. } => "workers rotate",
            Self::Revoke { .. } => "workers revoke",
            Self::Approve { .. } => "workers approve",
            Self::Update { .. } => "workers update",
        }
    }

    pub(crate) fn requires_admin(&self) -> bool {
        matches!(
            self,
            Self::Enroll { .. }
                | Self::Rotate { .. }
                | Self::Revoke { .. }
                | Self::Approve { .. }
                | Self::Update { .. }
        )
    }
}

/// Hub setup, Workspace, capability, and event commands.
pub enum SetupCommand {
    Workspaces(WorkspacesCommand),
    Prompts(PromptsCommand),
    Skills(SkillsCommand),
    Bindings(BindingsCommand),
    /// Read the Hub operations overview.
    Stats,
    /// Read the Hub-wide Worker approval policy.
    PolicyShow,
    /// Enable or disable automatic Worker approval.
    PolicySet {
        auto_approve: bool,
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
}

impl SetupCommand {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::Workspaces(command) => command.label(),
            Self::Prompts(command) => command.label(),
            Self::Skills(command) => command.label(),
            Self::Bindings(command) => command.label(),
            Self::Stats => "stats",
            Self::PolicyShow => "policy show",
            Self::PolicySet { .. } => "policy set",
            Self::CapabilitiesList => "capabilities list",
            Self::CapabilitiesAdd { .. } => "capabilities add",
            Self::CapabilitiesRemove { .. } => "capabilities remove",
            Self::EventsWatch { .. } => "events watch",
        }
    }

    pub(crate) fn requires_admin(&self) -> bool {
        match self {
            Self::Workspaces(command) => command.requires_admin(),
            Self::Prompts(command) => command.requires_admin(),
            Self::Skills(command) => command.requires_admin(),
            Self::Bindings(command) => command.requires_admin(),
            Self::PolicySet { .. }
            | Self::CapabilitiesAdd { .. }
            | Self::CapabilitiesRemove { .. } => true,
            Self::Stats | Self::PolicyShow | Self::CapabilitiesList | Self::EventsWatch { .. } => {
                false
            }
        }
    }
}

/// Workspace catalog commands; writes are Admin system configuration.
pub enum WorkspacesCommand {
    List,
    Show { id: String },
    Add { id: String, name: String },
    Update { id: String, name: Option<String> },
    Remove { id: String },
}

impl WorkspacesCommand {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::List => "workspaces list",
            Self::Show { .. } => "workspaces show",
            Self::Add { .. } => "workspaces add",
            Self::Update { .. } => "workspaces update",
            Self::Remove { .. } => "workspaces remove",
        }
    }

    pub(crate) fn requires_admin(&self) -> bool {
        matches!(
            self,
            Self::Add { .. } | Self::Update { .. } | Self::Remove { .. }
        )
    }
}

/// Prompt catalog commands.
pub enum PromptsCommand {
    List,
    Read { name: String },
    Put { name: String, file: String },
}

impl PromptsCommand {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::List => "prompts list",
            Self::Read { .. } => "prompts read",
            Self::Put { .. } => "prompts put",
        }
    }

    pub(crate) fn requires_admin(&self) -> bool {
        matches!(self, Self::Put { .. })
    }
}

/// Skill catalog commands.
pub enum SkillsCommand {
    List,
    Read { name: String },
    Put { name: String, directory: String },
}

impl SkillsCommand {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::List => "skills list",
            Self::Read { .. } => "skills read",
            Self::Put { .. } => "skills put",
        }
    }

    pub(crate) fn requires_admin(&self) -> bool {
        matches!(self, Self::Put { .. })
    }
}

/// Binding management commands.
pub enum BindingsCommand {
    Show {
        scope: String,
    },
    Set {
        scope: String,
        prompts: Vec<String>,
        skills: Vec<String>,
    },
}

impl BindingsCommand {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::Show { .. } => "bindings show",
            Self::Set { .. } => "bindings set",
        }
    }

    pub(crate) fn requires_admin(&self) -> bool {
        matches!(self, Self::Set { .. })
    }
}

fn usage(message: impl Into<String>) -> CliError {
    CliError::Usage(message.into())
}

/// Report an unknown top-level command, suggesting the closest known name.
fn unknown_top_level(raw: &str) -> CliError {
    CliError::Usage(with_suggestion(
        format!("unknown command {raw:?}"),
        raw,
        TOP_LEVEL_COMMANDS,
    ))
}

/// Report an unknown subcommand, suggesting the closest name in that group.
pub(super) fn unknown_subcommand(group: &str, raw: &str, candidates: &[&str]) -> CliError {
    CliError::Usage(with_suggestion(
        format!("unknown {group} command {raw:?}"),
        raw,
        candidates,
    ))
}

fn with_suggestion(mut message: String, raw: &str, candidates: &[&str]) -> String {
    if let Some(hint) = suggest(raw, candidates.iter().copied()) {
        message.push_str(&format!("\nhint: did you mean {hint:?}?"));
    }
    message
}

/// Parse the arguments after the executable name.
pub fn parse_args(args: &[String]) -> Result<ParsedCli, ParseFailure> {
    let mut scanner = Scanner::new(args);
    let command = match parse_command(&mut scanner) {
        Ok(command) => command,
        // A `--help` in a command's flag position wins over that command's own
        // diagnostics, so `tasks show --help` still prints the reference.
        Err(_) if scanner.help => Command::Help,
        // `scanner.json` is set only where a flag name is expected, so a value flag whose
        // value happens to be `--json` never switches the error format.
        Err(error) => {
            return Err(ParseFailure {
                error,
                json: scanner.json,
            })
        }
    };
    Ok(ParsedCli {
        json: scanner.json,
        command: if scanner.help { Command::Help } else { command },
    })
}

pub(crate) struct Scanner {
    tokens: Vec<String>,
    position: usize,
    /// The global `--json` output flag, set wherever a flag name is expected.
    json: bool,
    /// The global `--help`/`-h` flag, set wherever a flag name is expected.
    help: bool,
}

impl Scanner {
    fn new(args: &[String]) -> Self {
        Self {
            tokens: args.to_vec(),
            position: 0,
            json: false,
            help: false,
        }
    }

    fn take_token(&mut self) -> Option<String> {
        let token = self.tokens.get(self.position).cloned();
        if token.is_some() {
            self.position += 1;
        }
        token
    }

    /// Consume the global flags where the grammar expects a flag or command name.
    ///
    /// Values are always taken by `take_token`, so a token that merely looks global --
    /// the `--help` value of `--reason`, for example -- is never consumed here. Reports
    /// whether help was requested.
    fn leading_globals(&mut self) -> bool {
        while let Some(token) = self.tokens.get(self.position) {
            match token.as_str() {
                "--json" => self.json = true,
                "--help" | "-h" => self.help = true,
                _ => break,
            }
            self.position += 1;
        }
        self.help
    }

    fn value(&mut self, flag: &str) -> Result<String, CliError> {
        self.take_token()
            .ok_or_else(|| CliError::Usage(format!("{flag} requires a value")))
    }
}

fn parse_command(scanner: &mut Scanner) -> Result<Command, CliError> {
    // Global flags are only recognized where a flag name is expected, never in a
    // position occupied by a value.
    if scanner.leading_globals() {
        return Ok(Command::Help);
    }
    match scanner.take_token().as_deref() {
        Some("tasks") => parse_group(scanner, tasks::parse, Command::Tasks),
        Some("workers") => parse_group(scanner, workers::parse, Command::Workers),
        Some("workspaces") => parse_group(scanner, setup::parse_workspaces, |command| {
            Command::Setup(SetupCommand::Workspaces(command))
        }),
        Some("prompts") => parse_group(scanner, setup::parse_prompts, |command| {
            Command::Setup(SetupCommand::Prompts(command))
        }),
        Some("skills") => parse_group(scanner, setup::parse_skills, |command| {
            Command::Setup(SetupCommand::Skills(command))
        }),
        Some("bindings") => parse_group(scanner, setup::parse_bindings, |command| {
            Command::Setup(SetupCommand::Bindings(command))
        }),
        Some("capabilities") => parse_group(scanner, setup::parse_capabilities, |command| {
            Command::Setup(command)
        }),
        Some("stats") => parse_group(scanner, setup::parse_stats, |command| {
            Command::Setup(command)
        }),
        Some("policy") => parse_group(scanner, setup::parse_policy, |command| {
            Command::Setup(command)
        }),
        Some("events") => parse_group(scanner, setup::parse_events, |command| {
            Command::Setup(command)
        }),
        Some("context") => parse_group(scanner, local::parse_context, Command::Local),
        Some("result") => parse_group(scanner, local::parse_result, Command::Local),
        Some("progress") => parse_group(scanner, local::parse_progress, Command::Local),
        Some("done") => parse_group(scanner, local::parse_done, Command::Local),
        Some("deliverable") => parse_group(scanner, local::parse_deliverable, Command::Local),
        Some(other) => Err(unknown_top_level(other)),
        None => Err(CliError::Usage("missing command".to_string())),
    }
}

/// Dispatch one command group after consuming global flags in front of its subcommand.
fn parse_group<T>(
    scanner: &mut Scanner,
    parse: fn(&mut Scanner) -> Result<T, CliError>,
    wrap: fn(T) -> Command,
) -> Result<Command, CliError> {
    if scanner.leading_globals() {
        return Ok(Command::Help);
    }
    parse(scanner).map(wrap)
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
