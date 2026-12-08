//! Hand-written argument parser (no external parser crate).
//!
//! Every command is one English word. Shared scanning primitives and the flat command
//! table live here; each command family parses its own flags next to the behavior it
//! selects. A bare target is a Task ID; other resources use a typed locator such as
//! `worker:<id>`, `space:<id>`, `prompt:<scope>`, `capability:<name>`, `device:<id>`,
//! `credential:<id>`, `policy`, or `web-token`.

use myrlet_protocol::{ControlOperation, ExecutorKind, PermissionTier};

use crate::CliError;

mod auth;
mod command;
mod control;
mod flags;
mod flagsets;
mod local;
mod locator;
mod resources;
mod tasks;

use flags::suggest;
pub(crate) use flags::RawArgs;

pub use command::{
    AuthCommand, Command, CreateCommand, DeleteCommand, DownloadCommand, ListCommand, ShowCommand,
    TasksCommand, UpdateCommand,
};
use locator::*;

pub use tasks::TaskRoutingUpdate;

/// Default Hub base URL when `MYRLET_HUB_URL` is unset.
pub const DEFAULT_HUB_URL: &str = "http://127.0.0.1:4140";

/// The one-word commands, used for dispatch, typo suggestions, and help.
const COMMANDS: &[&str] = &[
    "list",
    "show",
    "download",
    "create",
    "update",
    "delete",
    "submit",
    "import",
    "trigger",
    "cancel",
    "retry",
    "finish",
    "take",
    "tree",
    "activity",
    "eligibility",
    "pause",
    "resume",
    "append",
    "control",
    "watch",
    "stats",
    "context",
    "progress",
    "result",
    "attach",
    "detach",
    "link",
    "unlink",
    "done",
    "login",
    "logout",
    "whoami",
    "enroll",
    "approve",
    "deny",
    "rotate",
    "revoke",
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

fn usage(message: impl Into<String>) -> CliError {
    CliError::Usage(message.into())
}

/// Report an unknown top-level command, suggesting the closest known name.
fn unknown_top_level(raw: &str) -> CliError {
    CliError::Usage(with_suggestion(
        format!("unknown command {raw:?}"),
        raw,
        COMMANDS,
    ))
}

/// Report an unknown choice within a command (a `list` kind, a `--flag` value, …).
pub(super) fn unknown_choice(context: &str, raw: &str, candidates: &[&str]) -> CliError {
    CliError::Usage(with_suggestion(
        format!("unknown {context} {raw:?}"),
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
        // `--help`/`-h` anywhere after a known command prints that command's usage; an
        // unknown command with `--help` still prints the grouped summary (`command` is
        // `None`). A flag value is consumed by `take_token`, so it never triggers this.
        Err(_) if scanner.help || scanner.remaining_help() => Command::Help(scanner.command),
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
        command: if scanner.help {
            Command::Help(scanner.command)
        } else {
            command
        },
    })
}

pub(crate) struct Scanner {
    tokens: Vec<String>,
    position: usize,
    /// The global `--json` output flag, set wherever a flag name is expected.
    json: bool,
    /// The global `--help`/`-h` flag, set wherever a flag name is expected.
    help: bool,
    /// The known one-word command being parsed, for per-command help.
    command: Option<&'static str>,
}

impl Scanner {
    fn new(args: &[String]) -> Self {
        Self {
            tokens: args.to_vec(),
            position: 0,
            json: false,
            help: false,
            command: None,
        }
    }

    fn take_token(&mut self) -> Option<String> {
        let token = self.tokens.get(self.position).cloned();
        if token.is_some() {
            self.position += 1;
        }
        token
    }

    /// Whether an unconsumed token asks for help.
    ///
    /// Used when a parser returns early, before its flag scan would reach a trailing
    /// `--help`; a value flag already consumed by `take_token` never remains here.
    fn remaining_help(&self) -> bool {
        self.tokens[self.position..]
            .iter()
            .any(|token| token == "--help" || token == "-h")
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
        return Ok(Command::Help(None));
    }
    let Some(word) = scanner.take_token() else {
        return Err(usage("missing command"));
    };
    scanner.command = COMMANDS.iter().copied().find(|command| *command == word);
    match word.as_str() {
        "list" => resources::parse_list(scanner).map(Command::List),
        "show" => resources::parse_show(scanner).map(Command::Show),
        "download" => resources::parse_download(scanner).map(Command::Download),
        "create" => resources::parse_create(scanner).map(Command::Create),
        "update" => resources::parse_update(scanner).map(Command::Update),
        "delete" => resources::parse_delete(scanner).map(Command::Delete),
        "submit" => tasks::parse_submit(scanner).map(Command::Tasks),
        "import" => tasks::parse_import(scanner).map(Command::Tasks),
        "trigger" => tasks::parse_trigger(scanner).map(Command::Tasks),
        "retry" => tasks::parse_retry(scanner).map(Command::Tasks),
        "cancel" => tasks::parse_cancel(scanner).map(Command::Tasks),
        "finish" => tasks::parse_finish(scanner).map(Command::Tasks),
        "take" => tasks::parse_take(scanner).map(Command::Tasks),
        "tree" => tasks::parse_tree(scanner).map(Command::Tasks),
        "activity" => tasks::parse_activity(scanner).map(Command::Tasks),
        "eligibility" => tasks::parse_eligibility(scanner).map(Command::Tasks),
        "pause" => control::parse(scanner, "pause", ControlOperation::Pause).map(Command::Tasks),
        "resume" => control::parse(scanner, "resume", ControlOperation::Resume).map(Command::Tasks),
        "append" => control::parse(scanner, "append", ControlOperation::Append).map(Command::Tasks),
        "control" => control::parse_status(scanner).map(Command::Tasks),
        "watch" => resources::parse_watch(scanner),
        "stats" => resources::parse_stats(scanner),
        "context" | "progress" | "result" | "attach" | "detach" | "link" | "unlink" | "done" => {
            local::parse(&word, scanner).map(Command::Local)
        }
        "login" => auth::parse_simple(scanner, AuthCommand::Login, "login"),
        "logout" => auth::parse_simple(scanner, AuthCommand::Logout, "logout"),
        "whoami" => auth::parse_simple(scanner, AuthCommand::Whoami, "whoami"),
        "enroll" => auth::parse_enroll(scanner),
        "approve" => auth::parse_approve(scanner),
        "deny" => auth::parse_deny(scanner),
        "rotate" => auth::parse_rotate(scanner),
        "revoke" => auth::parse_revoke(scanner),
        other => Err(unknown_top_level(other)),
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
