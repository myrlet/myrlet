//! Focused dispatch tests for consistent credential, JSON, and error behavior.

use crate::args::{Command, ShowCommand};
use crate::commands::Env;
use crate::CliError;

async fn execute_with_token(
    command: Command,
    admin_token: Option<&str>,
    credential_mode: Option<&str>,
) -> (Result<(), CliError>, Vec<u8>, Vec<u8>) {
    let env = Env {
        hub_url: "http://127.0.0.1:1",
        hub_ca_file: None,
        admin_token,
        home: None,
        credential_mode,
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let result =
        crate::commands::execute_with_stdin(&env, command, true, None, &mut stdout, &mut stderr)
            .await;
    (result, stdout, stderr)
}

async fn execute(
    command: Command,
    credential_mode: Option<&str>,
) -> (Result<(), CliError>, Vec<u8>, Vec<u8>) {
    execute_with_token(command, None, credential_mode).await
}

fn usage_message(error: CliError) -> String {
    match error {
        CliError::Usage(message) => message,
        CliError::Runtime(message) => panic!("expected a usage error, got runtime: {message}"),
        CliError::Timeout => panic!("expected a usage error, got timeout"),
    }
}

#[tokio::test]
async fn show_policy_is_refused_as_an_admin_command_before_any_request() {
    let (result, stdout, stderr) =
        execute(Command::Show(ShowCommand::Policy), Some("worker")).await;
    let message = usage_message(result.expect_err("show policy must require an Admin credential"));
    assert!(
        message.contains("requires an Admin credential"),
        "{message}"
    );
    assert!(stdout.is_empty(), "nothing is written to stdout");
    assert!(stderr.is_empty(), "dispatch writes no diagnostic itself");
}

#[tokio::test]
async fn admin_only_show_commands_share_the_same_local_refusal() {
    let (policy, _, _) = execute(Command::Show(ShowCommand::Policy), Some("worker")).await;
    let (settings, _, _) = execute(Command::Show(ShowCommand::Settings), Some("worker")).await;
    assert_eq!(
        usage_message(policy.expect_err("show policy is Admin-only")),
        usage_message(settings.expect_err("show settings is Admin-only")),
        "Admin-only show commands refuse a Worker credential identically"
    );
}

#[tokio::test]
async fn local_json_commands_need_no_credential_and_render_one_result_object() {
    let (result, stdout, stderr) = execute(Command::Version, Some("worker")).await;
    assert!(result.is_ok(), "{stderr:?}");
    assert!(stderr.is_empty());
    let value: serde_json::Value =
        serde_json::from_slice(&stdout).expect("--json writes one JSON result object");
    assert!(value["version"].is_string(), "{value}");
    assert!(value.get("revision").is_none() || value["revision"].is_string());
}

#[tokio::test]
async fn watch_timeout_is_silent_with_its_decision_on_stdout() {
    let (result, stdout, stderr) = execute_with_token(
        Command::Watch {
            limit: None,
            targets: vec!["R1DX502S605EFK24".into()],
            until_idle: false,
            until_settled: false,
            until_inbox: false,
            until_any: false,
            until_attention: false,
            space: None,
            inbox_after: None,
            after_event: None,
            epoch: None,
            round: None,
            timeout_seconds: Some(0),
        },
        Some("admin-token"),
        None,
    )
    .await;
    let error = result.expect_err("an expired watch wait is a timeout");
    assert_eq!(error.exit_code(), 8);
    assert!(matches!(error, CliError::Timeout));
    assert!(
        stderr.is_empty(),
        "a timeout writes no error line on stderr: {stderr:?}"
    );
    let decision: serde_json::Value =
        serde_json::from_slice(&stdout).expect("the timeout decision is one JSON object");
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(
        decision["remaining"],
        serde_json::json!(["R1DX502S605EFK24"])
    );
}
