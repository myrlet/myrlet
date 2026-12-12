//! Hand-written argument parser (no external parser crate).
//!
//! Every command is one English word. Shared scanning primitives and the flat command
//! table live here; each command family parses its own flags next to the behavior it
//! selects. A bare target is a Task ID; other resources use a typed locator such as
//! `worker:<id>`, `space:<id>`, `prompt:<scope>`, `capability:<name>`, `device:<id>`,
//! `credential:<id>`, `policy`, or `webtoken`.

use protocol::{ExecutorKind, PermissionTier};

use crate::help;
use crate::CliError;

mod auth;
mod command;
mod control;
mod flags;
mod flagsets;
mod local;
mod locator;
mod resources;
mod setup;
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

/// A command parser: everything from the command word to a validated [`Command`].
type CommandParser = fn(&mut Scanner) -> Result<Command, CliError>;

/// The one-word commands, their parsers, and their complete usage text.
///
/// This is the single registry used for dispatch, typo suggestions, and per-command help,
/// kept in the order used to break suggestion-distance ties.
const COMMANDS: &[(&str, CommandParser, &str)] = &[
    ("list", resources::parse_list, help::LIST),
    ("show", resources::parse_show, help::SHOW),
    ("download", resources::parse_download, help::DOWNLOAD),
    ("create", resources::parse_create, help::CREATE),
    ("update", resources::parse_update, help::UPDATE),
    ("delete", resources::parse_delete, help::DELETE),
    ("submit", tasks::parse_submit, help::SUBMIT),
    ("import", tasks::parse_import, help::IMPORT),
    ("check", setup::parse_check, help::CHECK),
    ("pair", setup::parse_pair, help::PAIR),
    ("trigger", tasks::parse_trigger, help::TRIGGER),
    ("cancel", tasks::parse_cancel, help::CANCEL),
    ("retry", tasks::parse_retry, help::RETRY),
    ("finish", tasks::parse_finish, help::FINISH),
    ("take", tasks::parse_take, help::TAKE),
    ("tree", tasks::parse_tree, help::TREE),
    ("activity", tasks::parse_activity, help::ACTIVITY),
    ("eligibility", tasks::parse_eligibility, help::ELIGIBILITY),
    ("append", control::parse, help::APPEND),
    ("close", control::parse_close, help::CLOSE),
    ("watch", resources::parse_watch, help::WATCH),
    ("stats", resources::parse_stats, help::STATS),
    ("context", local::parse_context, help::CONTEXT),
    ("progress", local::parse_progress, help::PROGRESS),
    ("result", local::parse_result, help::RESULT),
    ("attach", local::parse_attach, help::ATTACH),
    ("detach", local::parse_detach, help::DETACH),
    ("link", local::parse_link, help::LINK),
    ("unlink", local::parse_unlink, help::UNLINK),
    ("done", local::parse_done, help::DONE),
    ("login", auth::parse_login, help::LOGIN),
    ("logout", auth::parse_logout, help::LOGOUT),
    ("whoami", auth::parse_whoami, help::WHOAMI),
    ("enroll", auth::parse_enroll, help::ENROLL),
    ("approve", auth::parse_approve, help::APPROVE),
    ("deny", auth::parse_deny, help::DENY),
    ("rotate", auth::parse_rotate, help::ROTATE),
    ("revoke", auth::parse_revoke, help::REVOKE),
];

/// Complete usage for one command, if it is known.
pub(crate) fn help_for(name: &str) -> Option<&'static str> {
    let spec = COMMANDS.iter().find(|(command, _, _)| *command == name)?;
    Some(spec.2)
}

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
    let candidates = COMMANDS.iter().map(|(command, _, _)| *command);
    CliError::Usage(with_suggestion(
        format!("unknown command {raw:?}"),
        raw,
        candidates,
    ))
}

/// Report an unknown choice within a command (a `list` kind, a `--flag` value, …).
pub(super) fn unknown_choice(context: &str, raw: &str, candidates: &[&str]) -> CliError {
    CliError::Usage(with_suggestion(
        format!("unknown {context} {raw:?}"),
        raw,
        candidates.iter().copied(),
    ))
}

fn with_suggestion<'a>(
    mut message: String,
    raw: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> String {
    if let Some(hint) = suggest(raw, candidates) {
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
        let token = self.tokens.get(self.position).cloned()?;
        self.position += 1;
        Some(token)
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
    let Some(&(name, parse, _)) = COMMANDS
        .iter()
        .find(|(command, _, _)| *command == word.as_str())
    else {
        return Err(unknown_top_level(&word));
    };
    scanner.command = Some(name);
    parse(scanner)
}

/// Parse an Executor kind for `--preferred-executor-kind`.
pub fn parse_executor_kind(raw: &str) -> Result<ExecutorKind, CliError> {
    ExecutorKind::parse(raw).ok_or_else(|| {
        CliError::Usage(format!(
            "--preferred-executor-kind must be claude, codex, pi, or process, got {raw:?}"
        ))
    })
}

/// Parse an execution completion policy for `--completion-policy`.
pub fn parse_completion_policy(raw: &str) -> Result<protocol::CompletionPolicy, CliError> {
    protocol::CompletionPolicy::parse(raw).ok_or_else(|| {
        CliError::Usage(format!(
            "--completion-policy must be auto or manual, got {raw:?}"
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
