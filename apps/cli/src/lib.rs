//! Myrlet CLI library: argument parsing, command execution, and exit codes.

use std::{io::Write, process::ExitCode};

pub mod args;
mod bundle;
pub mod commands;
pub mod output;
mod template;

/// A CLI failure, mapped to a stable process exit code.
#[derive(Debug)]
pub enum CliError {
    Usage(String),
    Runtime(String),
    /// A targeted `watch` reached its whole-command deadline; its decision line is already
    /// on `stdout`, so no additional error line is written.
    Timeout,
}

impl CliError {
    pub fn exit_code(&self) -> u8 {
        match self {
            CliError::Usage(_) => 2,
            CliError::Runtime(_) => 1,
            CliError::Timeout => 8,
        }
    }
}

pub async fn run_with_io<W: Write, E: Write, F: Fn(&str) -> Option<String>>(
    args: &[String],
    env: F,
    stdout: &mut W,
    stderr: &mut E,
) -> ExitCode {
    run_with_io_inner(args, &env, None, stdout, stderr).await
}

/// Like [`run_with_io`], with an explicit standard-input line for tests that must not read
/// the shared test process stdin.
pub async fn run_with_io_with_stdin<W: Write, E: Write, F: Fn(&str) -> Option<String>>(
    args: &[String],
    env: F,
    stdin: &str,
    stdout: &mut W,
    stderr: &mut E,
) -> ExitCode {
    run_with_io_inner(args, &env, Some(stdin.to_string()), stdout, stderr).await
}

async fn run_with_io_inner<W: Write, E: Write, F: Fn(&str) -> Option<String>>(
    args: &[String],
    env: &F,
    stdin: Option<String>,
    stdout: &mut W,
    stderr: &mut E,
) -> ExitCode {
    let parsed = match args::parse_args(args) {
        Ok(parsed) => parsed,
        Err(failure) => return report(failure.error, failure.json, stderr),
    };
    let json = parsed.json;
    match dispatch(parsed, env, stdin, stdout, stderr).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => report(error, json, stderr),
    }
}

/// Write one failure: a single JSON object under `--json`, the human line otherwise.
///
/// A targeted `watch` timeout already printed its decision on `stdout`; it exits `8`
/// without a second error line.
fn report<E: Write>(error: CliError, json: bool, stderr: &mut E) -> ExitCode {
    let exit_code = error.exit_code();
    let message = match error {
        CliError::Usage(message) | CliError::Runtime(message) => message,
        CliError::Timeout => return ExitCode::from(exit_code),
    };
    let message = output::sanitize_terminal(&message);
    if json {
        let code = if exit_code == 2 {
            "UsageError"
        } else {
            "RuntimeError"
        };
        let payload = serde_json::json!({
            "error": {
                "code": code,
                "message": message,
                "exitCode": exit_code,
            }
        });
        let _ = serde_json::to_writer(&mut *stderr, &payload);
        let _ = writeln!(stderr);
    } else {
        let _ = writeln!(stderr, "error: {message}");
    }
    ExitCode::from(exit_code)
}

/// Run the parsed command.
///
/// Under `--json`, a command's *result* is a single JSON object on `stdout`, and a failure is
/// a structured error object on `stderr`. Human progress and diagnostics also go to `stderr`
/// so they never mix into a machine-readable result. Two shapes legitimately differ: `login`
/// writes its authorization progress to `stderr` ahead of the final error object, and `watch`
/// streams NDJSON (`snapshot`/`event` lines) on `stdout` because each line is its own result.
async fn dispatch<W: Write, E: Write, F: Fn(&str) -> Option<String>>(
    parsed: args::ParsedCli,
    env: &F,
    stdin: Option<String>,
    stdout: &mut W,
    stderr: &mut E,
) -> Result<(), CliError> {
    if let args::Command::Help(text) = &parsed.command {
        return stdout
            .write_all(text.as_bytes())
            .map_err(|error| CliError::Runtime(error.to_string()));
    }
    let hub_url = env("MYRLET_HUB_URL")
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| args::DEFAULT_HUB_URL.to_string());
    let hub_ca_file = env("MYRLET_HUB_CA_FILE").filter(|path| !path.trim().is_empty());
    let admin_token = env("MYRLET_ADMIN_TOKEN").filter(|token| !token.is_empty());
    let home = env("MYRLET_HOME").filter(|home| !home.trim().is_empty());
    let credential_mode = env("MYRLET_CREDENTIAL_MODE").filter(|mode| !mode.is_empty());
    let environment = commands::Env {
        hub_url: &hub_url,
        hub_ca_file: hub_ca_file.as_deref(),
        admin_token: admin_token.as_deref(),
        home: home.as_deref(),
        credential_mode: credential_mode.as_deref(),
    };
    commands::execute_with_stdin(
        &environment,
        parsed.command,
        parsed.json,
        stdin.as_deref(),
        stdout,
        stderr,
    )
    .await
}
