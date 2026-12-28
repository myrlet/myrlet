//! Focused dispatch tests for consistent credential, JSON, and error behavior.

use crate::args::{Command, ShowCommand};
use crate::commands::Env;
use crate::CliError;

const HUB_URL: &str = "http://127.0.0.1:1";

async fn execute_with_env(
    command: Command,
    admin_token: Option<&str>,
    home: Option<&str>,
    credential_mode: Option<&str>,
) -> (Result<(), CliError>, Vec<u8>, Vec<u8>) {
    let env = Env {
        hub_url: HUB_URL,
        hub_ca_file: None,
        admin_token,
        home,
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
    execute_with_env(command, None, None, credential_mode).await
}

fn worker_home() -> (tempfile::TempDir, String) {
    let root = tempfile::tempdir().expect("tempdir");
    let home = root.path().join("myrlet");
    let worker_dir = home.join("worker");
    protocol::ensure_private_dir(&home).expect("home directory");
    protocol::ensure_private_dir(&worker_dir).expect("worker directory");
    let binding = protocol::WorkerBinding {
        hub_origin: protocol::canonical_origin(HUB_URL).expect("Hub origin"),
        credentials: protocol::WorkerCredentials {
            worker_id: protocol::WorkerId::new("0000000000000000").expect("Worker ID"),
            credential: "worker-bearer".into(),
        },
    };
    let bytes = serde_json::to_vec(&binding).expect("encode binding");
    protocol::write_private_file_atomic(&worker_dir.join("credentials.json"), &bytes)
        .expect("write worker credentials");
    let home = home.to_string_lossy().into_owned();
    (root, home)
}

fn usage_message(error: CliError) -> String {
    match error {
        CliError::Usage(message) => message,
        CliError::Runtime(message) => panic!("expected a usage error, got runtime: {message}"),
        CliError::Timeout => panic!("expected a usage error, got timeout"),
    }
}

#[tokio::test]
async fn show_policy_refuses_a_worker_credential_locally_before_any_request() {
    let (_root, home) = worker_home();
    for credential_mode in [None, Some("worker")] {
        let (result, stdout, stderr) = execute_with_env(
            Command::Show(ShowCommand::Policy),
            None,
            Some(&home),
            credential_mode,
        )
        .await;
        let error = result.expect_err("show policy must refuse a Worker credential locally");
        assert_eq!(
            error.exit_code(),
            2,
            "an Admin-only command refusal is a usage error, never a Hub runtime error"
        );
        let message = usage_message(error);
        assert!(
            message.contains("requires an Admin credential"),
            "{message}"
        );
        assert!(stdout.is_empty(), "nothing is written to stdout");
        assert!(stderr.is_empty(), "dispatch writes no diagnostic itself");
    }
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
    let (result, stdout, stderr) = execute_with_env(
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
