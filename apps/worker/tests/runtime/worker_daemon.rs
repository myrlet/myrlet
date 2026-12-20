//! Worker configuration, credential handling, mandatory TLS verification, and HTTP
//! reporting against a stub Hub.
#![cfg(unix)]

use crate::support;

use std::os::unix::fs::PermissionsExt;

use execution::WorkerConfig;
use protocol::write_private_file_atomic;
use protocol::{ResultReportRequest, TaskId};
use support::{temp_home, write_config, Report, CONNECTION_ID, CREDENTIAL};
use worker::WorkerRuntime;
use worker_sdk::credentials::{load_credentials, save_credentials};
use worker_sdk::reporting::{HubReporter, ReportError};
use worker_sdk::tls::{build_http_client, build_tls_config, hub_ws_url};

const VALID_YAML: &str = r#"
hub: "http://127.0.0.1:4140"
shutdownTimeoutMs: 30000
slots: 4
capabilities: [docker, homelab-net]
executors:
  - kind: claude
    models: [claude-sonnet-5-5, claude-opus-5-5]
  - kind: codex
    path: /usr/local/bin/codex
    models: [gpt-5-codex]
  - kind: process
    path: /bin/sh
    args: ["-c", "true"]
"#;

const BAD_HUB_YAML: &str = r#"
hub: "ftp://hub.example"
slots: 0
"#;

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
    assert_eq!(inventory.os_family, execution::config::detect_os_family());
    assert_eq!(inventory.capabilities, ["docker", "homelab-net"]);
    let kinds: Vec<_> = inventory.executor_kinds().collect();
    assert_eq!(kinds.len(), 3);
    assert_eq!(kinds[0].as_str(), "claude");
    assert_eq!(kinds[2].as_str(), "process");
    assert_eq!(
        inventory.models_for(protocol::ExecutorKind::Claude),
        ["claude-sonnet-5-5", "claude-opus-5-5"]
    );
    assert_eq!(
        inventory.models_for(protocol::ExecutorKind::Codex),
        ["gpt-5-codex"]
    );
    assert!(inventory
        .models_for(protocol::ExecutorKind::Process)
        .is_empty());
    assert_eq!(execution::build_adapters(&config.executors).len(), 3);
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

    save_credentials(&path, &credentials, "https://example.test").expect("save credentials");
    let mode = std::fs::metadata(&path)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "credentials must be owner-only");
    assert_eq!(
        load_credentials(&path, "https://example.test").expect("load"),
        credentials
    );
    assert!(load_credentials(&path, "http://example.test").is_err());
    assert!(load_credentials(&path, "https://example.test:8443").is_err());
    let debug = format!("{credentials:?}");
    assert!(debug.contains("<redacted>"), "Debug must redact: {debug}");
    assert!(!debug.contains(CREDENTIAL), "Debug leaked the credential");

    std::fs::remove_file(&path).expect("remove credentials");
    assert!(
        load_credentials(&path, "https://example.test").is_err(),
        "missing must fail closed"
    );
    write_private_file_atomic(&path, b"{not json").expect("write corrupt");
    assert!(
        load_credentials(&path, "https://example.test").is_err(),
        "corrupt must fail closed"
    );
    save_credentials(&path, &credentials, "https://example.test").expect("save again");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    assert!(
        load_credentials(&path, "https://example.test").is_err(),
        "permissive must fail closed"
    );
}

#[test]
fn tls_config_rejects_unusable_ca_bundles() {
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
}

#[test]
fn hub_ws_url_requires_http_or_https() {
    assert_eq!(
        hub_ws_url("http://127.0.0.1:4140").expect("ws url"),
        "ws://127.0.0.1:4140/v1/worker/connect"
    );
    assert_eq!(
        hub_ws_url("https://hub.example:4140/").expect("wss url"),
        "wss://hub.example:4140/v1/worker/connect"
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
        Err(worker::RuntimeError::Lock(protocol::LockError::HeldBy { path, pid })) => {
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
async fn reporter_fences_progress_and_finish_with_the_connection_token() {
    let mut hub = support::start().await;
    let http = build_http_client(None).expect("http client");
    let reporter = HubReporter::new(hub.url.clone(), CREDENTIAL, http.clone());
    let task_id = TaskId::new("Q8DVKZVVB8V065P9").unwrap();
    let progress = support::progress_report(10, 1, "step one", 8);

    let receipt = reporter
        .post_progress(Some(CONNECTION_ID), &task_id, &progress)
        .await
        .expect("progress accepted");
    assert_eq!(receipt.task_id, task_id);
    assert_eq!(
        hub.next_report().await,
        Report::Progress {
            task_id: "Q8DVKZVVB8V065P9".to_owned(),
            connection_id: Some(CONNECTION_ID.to_owned()),
            report: progress.report.clone(),
        }
    );

    // A wrong connection token is a superseded write, not a delivery-epoch problem.
    let stale = reporter
        .post_progress(Some("conn_superseded"), &task_id, &progress)
        .await;
    assert!(matches!(stale, Err(ReportError::StaleWrite(_))));

    let denied = HubReporter::new(hub.url.clone(), "wrong-credential", http)
        .post_progress(Some(CONNECTION_ID), &task_id, &progress)
        .await;
    assert!(matches!(denied, Err(ReportError::Unauthorized)));

    let receipt = reporter
        .post_lifecycle(
            Some(CONNECTION_ID),
            &task_id,
            &protocol::LifecycleReport {
                seq: 1,
                observed_at_ms: 1,
                event: protocol::LifecycleEvent::Finish,
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        hub.next_report().await,
        Report::Lifecycle {
            task_id,
            connection_id: Some(connection),
            seq: 1,
            event: protocol::LifecycleEvent::Finish,
            ..
        } if task_id == "Q8DVKZVVB8V065P9" && connection == CONNECTION_ID
    ));
    assert_eq!(receipt.task_id, task_id);
    assert_eq!(receipt.seq, 1);
    assert!(!receipt.duplicate);
}

#[tokio::test]
async fn an_undecodable_success_reply_is_not_a_retryable_transport_failure() {
    let hub = support::start_with_malformed_result_reply().await;
    let http = build_http_client(None).expect("http client");
    let reporter = HubReporter::new(hub.url.clone(), CREDENTIAL, http);
    let request = ResultReportRequest {
        observed_at_ms: 10,
        text: Some(Some("result".to_owned())),
    };

    let error = reporter
        .post_result(
            Some(CONNECTION_ID),
            &TaskId::new("Q8DVKZVVB8V065P9").unwrap(),
            &request,
        )
        .await
        .expect_err("the reply body is not a Result receipt");
    assert!(matches!(error, ReportError::Decode(_)), "{error}");
    assert!(
        !error.is_retryable(),
        "an undecodable success reply must not tear down the WSS session"
    );
}
