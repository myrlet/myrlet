//! Worker configuration, credential handling, mandatory TLS verification, and HTTP
//! reporting against a stub Hub.

#![cfg(unix)]

mod support;

use std::os::unix::fs::PermissionsExt;

use myrlet_protocol::paths::{ensure_private_dir, write_private_file_atomic, MyrletHome};
use myrlet_protocol::{ResultReportRequest, TaskId};
use myrlet_worker_daemon::credentials::{load_credentials, save_credentials};
use myrlet_worker_daemon::reporting::{HubReporter, ReportError};
use myrlet_worker_daemon::tls::{build_http_client, build_tls_config, hub_ws_url};
use myrlet_worker_daemon::{WorkerConfig, WorkerRuntime};
use support::{Report, CONNECTION_ID, CREDENTIAL};

const VALID_YAML: &str = r#"
hub: "http://127.0.0.1:4140"
shutdownTimeoutMs: 30000
slots: 4
capabilities: [docker, homelab-net]
executors:
  - kind: claude
  - kind: codex
    path: /usr/local/bin/codex
  - kind: process
    path: /bin/sh
    args: ["-c", "true"]
"#;

const BAD_HUB_YAML: &str = r#"
hub: "ftp://hub.example"
slots: 0
"#;

fn temp_home() -> (tempfile::TempDir, MyrletHome) {
    let directory = tempfile::tempdir().expect("temp dir");
    let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
    ensure_private_dir(&home.worker_dir()).expect("worker dir");
    (directory, home)
}

fn write_config(home: &MyrletHome, yaml: &str) {
    write_private_file_atomic(&home.worker_config(), yaml.as_bytes()).expect("write config");
}

#[test]
fn flat_worker_yaml_derives_slots_and_inventory() {
    let (_directory, home) = temp_home();
    write_config(&home, VALID_YAML);

    let config = WorkerConfig::load(&home.worker_config()).expect("valid configuration");
    assert_eq!(config.hub, "http://127.0.0.1:4140");
    assert_eq!(config.shutdown_timeout_ms(), 30_000);
    assert_eq!(config.capabilities, ["docker", "homelab-net"]);

    let slot_ids: Vec<String> = config.slot_ids().iter().map(ToString::to_string).collect();
    assert_eq!(slot_ids, ["slot-1", "slot-2", "slot-3", "slot-4"]);

    let inventory = config.inventory();
    assert_eq!(inventory.slots, 4);
    assert_eq!(inventory.capabilities, ["docker", "homelab-net"]);
    assert_eq!(inventory.executor_kinds.len(), 3);
    assert_eq!(inventory.executor_kinds[0].as_str(), "claude");
    assert_eq!(inventory.executor_kinds[2].as_str(), "process");
    assert_eq!(config.build_adapters().len(), 3);
}

#[test]
fn worker_yaml_rejects_unknown_removed_and_invalid_shapes() {
    let (_directory, home) = temp_home();
    let path = home.worker_config();

    // Legacy shapes from before #41 no longer decode.
    for legacy in [
        "hubUrl: http://127.0.0.1:4140\nslots: []\n".to_owned(),
        "hub: http://h\nslots: 1\nexecutors:\n  - kind: process\n    id: exec-1\n".to_owned(),
        "hub: http://h\nslots: 1\nexecutors:\n  - kind: claude\n    timeoutSeconds: 30\n"
            .to_owned(),
        "hub: http://h\nslots: 1\nexecutors:\n  - kind: claude\n    args: [\"-y\"]\n".to_owned(),
        "hub: http://h\nslots: 1\nexecutors:\n  - kind: claude\n  - kind: claude\n".to_owned(),
        "hub: http://h\nslots: 1\n".to_owned(),
        "hub: http://h\nslots: 257\nexecutors:\n  - kind: pi\n".to_owned(),
        "hub: http://h\nslots: 0\nunknownKey: true\n".to_owned(),
    ] {
        write_config(&home, &legacy);
        assert!(
            WorkerConfig::load(&path).is_err(),
            "must reject: {legacy:?}"
        );
    }

    // A default Slot count is 0, so a Worker with no slots never claims.
    write_config(&home, "hub: http://h\n");
    let config = WorkerConfig::load(&path).expect("minimal configuration");
    assert_eq!(config.slots, 0);
    assert!(config.slot_ids().is_empty());
    assert_eq!(config.shutdown_timeout_ms(), 30_000, "default drain bound");

    write_config(&home, BAD_HUB_YAML);
    assert!(WorkerConfig::load(&path).is_err(), "non-http hub must fail");
}

#[test]
fn worker_yaml_never_reads_hub_environment_overrides() {
    let (_directory, home) = temp_home();
    write_config(&home, VALID_YAML);

    // Set every removed variable to a value that would be wrong if it were still read.
    std::env::set_var("MYRLET_HUB_URL", "http://evil.example:9");
    std::env::set_var("MYRLET_HUB_CA_FILE", "/nonexistent/ca.pem");
    std::env::set_var("MYRLET_WORKER_SHUTDOWN_TIMEOUT_MS", "1");
    let config = WorkerConfig::load(&home.worker_config()).expect("configuration");
    std::env::remove_var("MYRLET_HUB_URL");
    std::env::remove_var("MYRLET_HUB_CA_FILE");
    std::env::remove_var("MYRLET_WORKER_SHUTDOWN_TIMEOUT_MS");

    assert_eq!(config.hub, "http://127.0.0.1:4140");
    assert!(config.hub_ca_file.is_none());
    assert_eq!(config.shutdown_timeout_ms(), 30_000);
}

#[test]
fn worker_yaml_rejects_a_world_readable_or_symlinked_file() {
    let (_directory, home) = temp_home();
    let path = home.worker_config();
    write_config(&home, VALID_YAML);
    WorkerConfig::load(&path).expect("private config loads");

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    assert!(
        WorkerConfig::load(&path).is_err(),
        "a group/world-readable worker.yaml fails closed"
    );

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
    let link = home.worker_dir().join("linked.yaml");
    std::os::unix::fs::symlink(&path, &link).expect("symlink");
    assert!(
        WorkerConfig::load(&link).is_err(),
        "a symlinked worker.yaml fails closed"
    );
}

#[test]
fn credentials_are_private_and_fail_closed() {
    let (_directory, home) = temp_home();
    let path = home.worker_credentials();
    let credentials = support::credentials();

    save_credentials(&path, &credentials).expect("save credentials");
    let mode = std::fs::metadata(&path)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "credentials must be owner-only");
    assert_eq!(load_credentials(&path).expect("load"), credentials);
    let debug = format!("{credentials:?}");
    assert!(debug.contains("<redacted>"), "Debug must redact: {debug}");
    assert!(!debug.contains(CREDENTIAL), "Debug leaked the credential");

    std::fs::remove_file(&path).expect("remove credentials");
    assert!(load_credentials(&path).is_err(), "missing must fail closed");
    write_private_file_atomic(&path, b"{not json").expect("write corrupt");
    assert!(load_credentials(&path).is_err(), "corrupt must fail closed");
    save_credentials(&path, &credentials).expect("save again");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    assert!(
        load_credentials(&path).is_err(),
        "permissive must fail closed"
    );
}

#[test]
fn tls_verification_is_always_on() {
    assert!(build_tls_config(None).is_ok());
    assert!(build_http_client(None).is_ok());

    let (_directory, home) = temp_home();
    let missing = home.worker_dir().join("absent-ca.pem");
    assert!(build_tls_config(Some(&missing)).is_err());
    assert!(build_http_client(Some(&missing)).is_err());
    let invalid = home.worker_dir().join("invalid-ca.pem");
    let pem = b"-----BEGIN CERTIFICATE-----\nnot base64\n-----END CERTIFICATE-----\n";
    std::fs::write(&invalid, pem).expect("write CA bundle");
    assert!(build_tls_config(Some(&invalid)).is_err());
    assert!(build_http_client(Some(&invalid)).is_err());

    assert_eq!(
        hub_ws_url("http://127.0.0.1:4140").expect("ws url"),
        "ws://127.0.0.1:4140/v1/workers/connect"
    );
    assert_eq!(
        hub_ws_url("https://hub.example:4140/").expect("wss url"),
        "wss://hub.example:4140/v1/workers/connect"
    );
    assert!(hub_ws_url("ftp://hub.example").is_err());
}

#[tokio::test]
async fn a_second_runtime_on_the_same_home_fails_closed_naming_the_holder() {
    let (_directory, home) = temp_home();
    write_config(
        &home,
        &support::process_yaml("http://127.0.0.1:4140", 1, &["true"]),
    );

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let first = WorkerRuntime::new(home.clone(), config.clone(), support::credentials())
        .expect("first runtime holds the lock");
    let lock = home.worker_lock();
    assert_eq!(
        std::fs::read_to_string(&lock)
            .expect("lock file is readable")
            .trim(),
        std::process::id().to_string()
    );

    match WorkerRuntime::new(home.clone(), config.clone(), support::credentials()) {
        Err(myrlet_worker_daemon::RuntimeError::Lock(myrlet_protocol::LockError::HeldBy {
            path,
            pid,
        })) => {
            assert_eq!(path, lock);
            assert_eq!(pid, std::process::id(), "the holder PID is named");
        }
        Err(other) => panic!("unexpected error: {other}"),
        Ok(_) => panic!("a second Worker must not share this MYRLET_HOME"),
    }

    drop(first);
    WorkerRuntime::new(home, config, support::credentials()).expect("lock is free again");
}

#[tokio::test]
async fn reporter_sends_the_connection_token_and_dedupes_finish() {
    let mut hub = support::start().await;
    let http = build_http_client(None).expect("http client");
    let reporter = HubReporter::new(hub.url.clone(), CREDENTIAL, http.clone());
    let task_id = TaskId::new("task_report");
    let progress = support::progress_report(10, 1, "step one", Some(8_000));

    let receipt = reporter
        .post_progress(CONNECTION_ID, &task_id, &progress)
        .await
        .expect("progress accepted");
    assert_eq!(receipt.task_id, task_id);
    assert_eq!(
        hub.next_report().await,
        Report::Progress {
            task_id: "task_report".to_owned(),
            connection_id: Some(CONNECTION_ID.to_owned()),
            report: progress.report.clone(),
        }
    );

    // A wrong connection token is a superseded write, not a delivery-epoch problem.
    let stale = reporter
        .post_progress("conn_superseded", &task_id, &progress)
        .await;
    assert!(matches!(stale, Err(ReportError::StaleWrite(_))));

    let denied = HubReporter::new(hub.url.clone(), "wrong-credential", http)
        .post_progress(CONNECTION_ID, &task_id, &progress)
        .await;
    assert!(matches!(denied, Err(ReportError::Unauthorized)));

    let (first, second) = tokio::join!(
        reporter.post_finish(CONNECTION_ID, &task_id),
        reporter.post_finish(CONNECTION_ID, &task_id)
    );
    let results = [first, second];
    let posted = results
        .iter()
        .filter(|result| matches!(result, Ok(Some(_))))
        .count();
    let deduped = results
        .iter()
        .filter(|result| matches!(result, Ok(None)))
        .count();
    assert_eq!((posted, deduped), (1, 1), "finish must post once");
    assert_eq!(
        hub.next_report().await,
        Report::Finish {
            task_id: "task_report".to_owned(),
            connection_id: Some(CONNECTION_ID.to_owned()),
        }
    );
}

#[tokio::test]
async fn an_undecodable_success_reply_is_not_a_retryable_transport_failure() {
    let hub = support::start_with_malformed_result_reply().await;
    let http = build_http_client(None).expect("http client");
    let reporter = HubReporter::new(hub.url.clone(), CREDENTIAL, http);
    let request = ResultReportRequest {
        observed_at_ms: 10,
        text: Some("result".to_owned()),
    };

    let error = reporter
        .post_result(CONNECTION_ID, &TaskId::new("task_report"), &request)
        .await
        .expect_err("the reply body is not a Result receipt");
    assert!(matches!(error, ReportError::Decode(_)), "{error}");
    assert!(
        !error.is_retryable(),
        "an undecodable success reply must not tear down the WSS session"
    );
}
