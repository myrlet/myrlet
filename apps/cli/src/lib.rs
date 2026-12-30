//! Myrlet CLI library: argument parsing, command execution, and exit codes.

use std::{io::Write, process::ExitCode};

pub mod args;
mod bundle;
pub mod commands;
mod input;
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

/// Stable process exit codes owned by [`CliError`].
const EXIT_RUNTIME: u8 = 1;
const EXIT_USAGE: u8 = 2;
const EXIT_TIMEOUT: u8 = 8;

impl CliError {
    pub fn exit_code(&self) -> u8 {
        match self {
            CliError::Usage(_) => EXIT_USAGE,
            CliError::Runtime(_) => EXIT_RUNTIME,
            CliError::Timeout => EXIT_TIMEOUT,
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
    let (message, code) = match error {
        CliError::Usage(message) => (message, "UsageError"),
        CliError::Runtime(message) => (message, "RuntimeError"),
        CliError::Timeout => return ExitCode::from(exit_code),
    };
    if json {
        // JSON escaping already neutralizes control characters; keep the value exact.
        let payload = serde_json::json!({
            "error": {
                "code": code,
                "message": message,
                "exitCode": exit_code,
            }
        });
        let _ = output::to_json(stderr, &payload);
    } else {
        let _ = writeln!(stderr, "error: {}", output::sanitize_terminal(&message));
    }
    ExitCode::from(exit_code)
}

/// Resolve the default operator `MYRLET_HOME` from `$XDG_CONFIG_HOME/myrlet` or
/// `$HOME/.config/myrlet` when unset.
fn default_operator_home<F: Fn(&str) -> Option<String>>(env: &F) -> Option<String> {
    if let Some(config) = env("XDG_CONFIG_HOME").filter(|value| !value.trim().is_empty()) {
        return Some(
            std::path::Path::new(&config)
                .join("myrlet")
                .to_string_lossy()
                .into_owned(),
        );
    }
    env("HOME")
        .filter(|value| !value.trim().is_empty())
        .map(|home| {
            std::path::Path::new(&home)
                .join(".config")
                .join("myrlet")
                .to_string_lossy()
                .into_owned()
        })
}

/// Resolve the stored CLI credential's `hubOrigin` without exposing its token.
fn stored_hub_origin(home: Option<&str>, command: &args::Command) -> Option<String> {
    if command.requires_explicit_home()
        || matches!(
            command,
            args::Command::Help(_) | args::Command::Version | args::Command::Completions(_)
        )
    {
        return None;
    }
    let home = protocol::MyrletHome::resolve(Some(std::path::Path::new(home?))).ok()?;
    protocol::load_admin_hub_origin(&home.admin_credentials())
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
            .and_then(|()| {
                if parsed.json {
                    Ok(())
                } else {
                    output::onboarding_tip(stdout)
                }
            })
            .map_err(|error| CliError::Runtime(error.to_string()));
    }
    let explicit_home = env("MYRLET_HOME").filter(|home| !home.trim().is_empty());
    let home = if explicit_home.is_some() {
        explicit_home
    } else if parsed.command.requires_explicit_home() {
        None
    } else {
        default_operator_home(&env)
    };
    let hub_url = match env("MYRLET_HUB_URL").filter(|url| !url.trim().is_empty()) {
        Some(url) => url,
        None => stored_hub_origin(home.as_deref(), &parsed.command)
            .unwrap_or_else(|| args::DEFAULT_HUB_URL.to_string()),
    };
    let hub_ca_file = env("MYRLET_HUB_CA_FILE").filter(|path| !path.trim().is_empty());
    let admin_token = env("MYRLET_ADMIN_TOKEN").filter(|token| !token.is_empty());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_keep_stable_exit_codes() {
        assert_eq!(CliError::Runtime("failed".into()).exit_code(), 1);
        assert_eq!(CliError::Usage("bad flag".into()).exit_code(), 2);
        assert_eq!(CliError::Timeout.exit_code(), 8);
    }

    #[test]
    fn json_errors_are_one_structured_line_with_the_matching_code() {
        let mut stderr = Vec::new();
        let code = report(CliError::Usage("bad\u{1b} flag".into()), true, &mut stderr);
        assert_eq!(code, ExitCode::from(2));
        assert!(stderr.ends_with(b"\n"));
        let payload: serde_json::Value = serde_json::from_slice(&stderr).expect("JSON error");
        assert_eq!(payload["error"]["code"], "UsageError");
        assert_eq!(payload["error"]["exitCode"], 2);
        assert_eq!(
            payload["error"]["message"], "bad\u{1b} flag",
            "--json keeps the exact message and lets JSON escaping carry control characters"
        );

        let mut human = Vec::new();
        assert_eq!(
            report(CliError::Usage("bad\u{1b} flag".into()), false, &mut human),
            ExitCode::from(2)
        );
        assert_eq!(
            String::from_utf8(human).unwrap(),
            "error: bad\u{FFFD} flag\n"
        );

        let mut stderr = Vec::new();
        let code = report(CliError::Runtime("no Hub".into()), true, &mut stderr);
        assert_eq!(code, ExitCode::from(1));
        let payload: serde_json::Value = serde_json::from_slice(&stderr).expect("JSON error");
        assert_eq!(payload["error"]["code"], "RuntimeError");
        assert_eq!(payload["error"]["exitCode"], 1);
    }

    #[test]
    fn a_watch_timeout_exits_8_without_another_error_line() {
        let mut stderr = Vec::new();
        for json in [false, true] {
            stderr.clear();
            let code = report(CliError::Timeout, json, &mut stderr);
            assert_eq!(code, ExitCode::from(8));
            assert!(stderr.is_empty(), "timeout wrote {stderr:?}");
        }
    }
}
