//! Command-line grammar declared with clap derive.
//!
//! clap owns tokenizing, flags, conflicts, help, and typo suggestions. This module keeps
//! only what clap cannot express: typed locators ([`Target`]) and the cross-field domain
//! rules that turn one parsed verb into a validated [`Command`]. Every command is one English
//! word; a bare target is a Task ID and other resources use a typed locator such as
//! `worker:<id>`, `space:<id>`, `prompt:<id>`, `capability:<name>`, `credential:<id>`,
//! `schedule:<id>`, `policy`, `webtoken`, or `password`.

use clap::{CommandFactory, Parser};

use crate::CliError;

mod command;
mod locator;
mod resolve;
mod resource;
mod task;
mod verb;

pub use command::{
    AnswerCommand, AuthCommand, ChatCommand, ChatListCommand, ChatPostCommand, Command,
    CompletionShell, CreateCommand, DeleteCommand, DownloadCommand, DownloadTarget, ExportCommand,
    ExportFormat, ListCommand, McpConfigClient, RoleUpdate, ShowCommand, TasksCommand,
    UpdateCommand, WorkerConfigExecutor, WorkerConfigExecutorModels, WorkerConfigUpdate,
};

use verb::Verb;

/// Default Hub base URL when `MYRLET_HUB_URL` is unset.
pub const DEFAULT_HUB_URL: &str = "http://127.0.0.1:4140";

const AFTER_HELP: &str = "\
Targets: a bare target is a Task ID; other resources use worker:<id>, space:<id>,
prompt:hub | prompt:space:<id> | prompt:worker:<id> | prompt:<key>, role:<name>,
doc:hub:memory | doc:space:<id>:board | doc:space:<id>:memory,
capability:<name>, credential:<id>, schedule:<id>, webhook:<id>, event-subscription:<id>,
message:<id>, policy, settings, webtoken, or password. --local selects Hub-local Root and
never uses HTTP. Results go to stdout; diagnostics go to stderr.

Examples:
  myrlet list tasks --status idle
  myrlet submit --title Review --prompt 'Review the PR' --completion-policy manual
  myrlet show <task-id> --round 2
  myrlet rounds <task-id>
  myrlet show prompt:hub
  myrlet show prompt:review
  myrlet show role:pr-reviewer
  myrlet show settings
  myrlet update settings --mcp-mode light_actions
  myrlet update prompt:space:myrlet --file prompts/spaces/myrlet.md
  myrlet show doc:space:myrlet:board
  myrlet update doc:hub:memory --file memory.md --expected-revision 0
  myrlet context <task-id>
  myrlet attach <task-id> report.pdf
  printf '%s\\n' \"$code\" | myrlet pair --hub-url https://myrlet.example.com
  myrlet done <task-id>
  myrlet done <task-id> --close

Environment:
  MYRLET_HUB_URL       Hub URL (falls back to stored origin, then http://127.0.0.1:4140)
  MYRLET_ADMIN_TOKEN   API credential override at its issued tier; never Local Root
  MYRLET_CREDENTIAL_MODE  set to `worker` by a launching Worker; uses only that Worker credential
  MYRLET_HUB_CA_FILE   optional additional PEM CA bundle
  MYRLET_HOME          credentials and local control sockets

Exit codes: 0 success, 1 runtime error, 2 usage error, 8 watch or append --wait timeout.";

/// Myrlet Hub CLI for humans and Owner Agents
#[derive(Parser)]
#[command(
    name = "myrlet",
    version,
    after_help = AFTER_HELP,
    disable_help_subcommand = true,
    arg_required_else_help = false
)]
struct Cli {
    /// Write one JSON result to stdout and JSON errors to stderr
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    verb: Verb,
}

/// The complete clap command definition, used to generate shell completions.
pub fn command() -> clap::Command {
    Cli::command()
}

/// A parse failure plus whether `--json` was requested, which selects the error format.
pub struct ParseFailure {
    pub error: CliError,
    pub json: bool,
}

/// Parsed command line: the global `--json` flag plus the selected command.
pub struct ParsedCli {
    pub json: bool,
    pub command: Command,
}

/// Read and decode one JSON host file (a TaskDefinition or Schedule template).
pub(super) fn read_json_file<T: serde::de::DeserializeOwned>(path: &str) -> Result<T, CliError> {
    let text = crate::input::read_file_text(
        path,
        protocol::MAX_REQUEST_BODY_BYTES,
        &format!("JSON file {path:?}"),
    )?;
    serde_json::from_str(&text)
        .map_err(|error| CliError::Runtime(format!("failed to decode {path}: {error}")))
}

fn usage(message: impl Into<String>) -> CliError {
    CliError::Usage(message.into())
}

/// Parse the arguments after the executable name.
///
/// `--help`/`-h` yields [`Command::Help`]. A clap failure becomes a usage error; its format
/// follows a `--json` flag clap recognized before the failure.
pub fn parse_args(args: &[String]) -> Result<ParsedCli, ParseFailure> {
    let argv = || std::iter::once("myrlet").chain(args.iter().map(String::as_str));
    match Cli::try_parse_from(argv()) {
        Ok(cli) => match cli.verb.resolve() {
            Ok(command) => Ok(ParsedCli {
                json: cli.json,
                command,
            }),
            Err(error) => Err(ParseFailure {
                error,
                json: cli.json,
            }),
        },
        Err(error) if error.kind() == clap::error::ErrorKind::DisplayVersion => Ok(ParsedCli {
            json: args.iter().any(|arg| arg == "--json"),
            command: Command::Version,
        }),
        Err(error) if !error.use_stderr() => Ok(ParsedCli {
            json: args.iter().any(|arg| arg == "--json"),
            command: Command::Help(error.render().to_string()),
        }),
        Err(error) => {
            let json = Cli::command()
                .ignore_errors(true)
                .try_get_matches_from(argv())
                .ok()
                .and_then(|matches| matches.get_one::<bool>("json").copied())
                .unwrap_or(false);
            let rendered = error.render().to_string();
            let message = rendered.strip_prefix("error: ").unwrap_or(&rendered);
            Err(ParseFailure {
                error: usage(message.trim_end()),
                json,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    /// clap validates every command, argument, group, and conflict reference.
    #[test]
    fn grammar_definition_is_consistent() {
        use clap::CommandFactory;
        super::Cli::command().debug_assert();
    }

    #[test]
    fn inapplicable_flags_are_rejected_for_message_role_and_show() {
        use super::parse_args;
        use crate::CliError;
        for (argv, needle) in [
            (
                vec![
                    "create",
                    "message",
                    "--task-id",
                    "R1DX502S605EFK24",
                    "--message",
                    "hi",
                    "--tier",
                    "owner",
                ],
                "--tier does not apply",
            ),
            (
                vec![
                    "create",
                    "message",
                    "--task-id",
                    "R1DX502S605EFK24",
                    "--message",
                    "hi",
                    "--label",
                    "ops",
                ],
                "--label does not apply",
            ),
            (
                vec![
                    "update",
                    "role:reviewer",
                    "--file",
                    "role.json",
                    "--expected-revision",
                    "2",
                ],
                "--expected-revision does not apply",
            ),
            (
                vec!["show", "R1DX502S605EFK24", "--grants", "--round", "2"],
                "--grants applies only to space:<id>",
            ),
        ] {
            let args: Vec<String> = argv.iter().map(|arg| arg.to_string()).collect();
            let failure = parse_args(&args).err().expect("expected a usage error");
            assert!(!failure.json, "{argv:?}");
            let message = match failure.error {
                CliError::Usage(message) | CliError::Runtime(message) => message,
                CliError::Timeout => "operation timed out".to_string(),
            };
            assert!(message.contains(needle), "{argv:?}: {message}");
        }
    }
}
