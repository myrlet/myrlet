//! Environment isolation and startup configuration validation for the all-in-one
//! entrypoint. The fixture clears inherited CLI selectors before applying test-specific
//! overrides so each case controls exactly what the entrypoint sees.

use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;

use protocol::ensure_private_dir;

use super::entrypoint::{wait_worker_approved, Entrypoint, Fixture};
use crate::harness::{binaries, free_port, write_script};

fn write_private(path: &Path, contents: &str) {
    std::fs::write(path, contents).expect("write private file");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .expect("private file mode");
}

#[tokio::test]
async fn an_inherited_admin_token_refuses_the_all_in_one_startup() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let bind = format!("127.0.0.1:{}", free_port());

    let mut entry = fixture.start_with_env(
        (&hub_bin, &worker_bin, &cli_bin),
        &home,
        &bind,
        "admin-token.log",
        Some("shared"),
        &[("MYRLET_ADMIN_TOKEN", "must-not-be-inherited")],
    );
    let status = entry.wait_exit(Duration::from_secs(15));
    assert!(
        !status.success(),
        "an inherited Admin token must refuse startup"
    );
    let log = entry.log();
    assert!(
        log.contains("MYRLET_ADMIN_TOKEN must not be set"),
        "the entrypoint names the forbidden variable: {log}"
    );
    assert!(
        entry.logged_daemon_pids().is_none(),
        "no daemon starts with an inherited Admin token: {log}"
    );
    assert!(
        !home.join("worker/credentials.json").exists(),
        "a refused startup enrolls no Worker"
    );
}

#[tokio::test]
async fn inherited_harness_cli_selectors_do_not_break_all_in_one_startup() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let ca_file = fixture.path("not-a-ca-bundle.pem");
    write_private(&ca_file, "not a PEM certificate\n");
    let ca_file = ca_file.to_str().expect("utf-8 fixture path");
    let bind = format!("127.0.0.1:{}", free_port());

    let mut entry = fixture.start_with_env(
        (&hub_bin, &worker_bin, &cli_bin),
        &home,
        &bind,
        "inherited-cli-env.log",
        Some("shared"),
        &[
            ("MYRLET_CREDENTIAL_MODE", "worker"),
            ("MYRLET_HUB_URL", "http://127.0.0.1:1"),
            ("MYRLET_HUB_CA_FILE", ca_file),
        ],
    );
    let worker_id = wait_worker_approved(
        &entry,
        &cli_bin,
        &home,
        "the local worker despite inherited CLI selectors",
    );
    assert_eq!(
        worker_id.len(),
        16,
        "the Hub assigned a canonical Worker ID"
    );
    entry.stop();
}

#[tokio::test]
async fn an_invalid_hub_bind_address_refuses_startup_before_any_daemon() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let hub_dir = home.join("hub");
    ensure_private_dir(&hub_dir).expect("create hub dir");
    write_private(
        &hub_dir.join("hub.yaml"),
        "bindAddr: 127.0.0.1:not-a-port\n",
    );
    let bind = format!("127.0.0.1:{}", free_port());

    let mut entry = Entrypoint::start(
        (&hub_bin, &worker_bin, &cli_bin),
        &home,
        &bind,
        &fixture.path("invalid-bind.log"),
        Some("shared"),
        &[],
    );
    let status = entry.wait_exit(Duration::from_secs(15));
    assert!(
        !status.success(),
        "an invalid bind address must refuse startup"
    );
    let log = entry.log();
    assert!(
        log.contains("hub.yaml bindAddr must look like <host>:<port>"),
        "the entrypoint names the invalid bind address: {log}"
    );
    assert!(
        entry.logged_daemon_pids().is_none(),
        "no daemon starts for an invalid bind address: {log}"
    );
    assert!(
        !home.join("hub/hub.lock").exists(),
        "the Hub never acquires its instance lock"
    );
}

#[tokio::test]
async fn a_missing_hub_configuration_is_generated_privately() {
    let fixture = Fixture::new();
    let home = fixture.home();
    let bin_dir = fixture.path("stub-bin");
    // The stub exits immediately after the entrypoint writes its default configuration, so
    // this exercises generation without binding the image's fixed default port.
    let hub = write_script(&bin_dir, "hub", "#!/bin/sh\nexit 1\n");
    let worker = write_script(&bin_dir, "worker", "#!/bin/sh\nexit 1\n");
    let cli = write_script(&bin_dir, "cli", "#!/bin/sh\nexit 1\n");

    let mut entry = Entrypoint::start(
        (&hub, &worker, &cli),
        &home,
        "127.0.0.1:4140",
        &fixture.path("default-config.log"),
        Some("shared"),
        &[],
    );
    let status = entry.wait_exit(Duration::from_secs(15));
    assert!(
        !status.success(),
        "the stub Hub ends startup with a failure"
    );
    let log = entry.log();
    assert!(
        log.contains("no hub configuration at"),
        "the entrypoint reports the generated configuration: {log}"
    );
    let path = home.join("hub/hub.yaml");
    let contents = std::fs::read_to_string(&path).expect("generated hub.yaml");
    assert_eq!(contents, "bindAddr: 0.0.0.0:4140\n");
    let metadata = std::fs::metadata(&path).expect("generated metadata");
    assert_eq!(
        metadata.mode() & 0o077,
        0,
        "generated hub.yaml is owner-only"
    );
}

#[tokio::test]
async fn a_symlinked_worker_directory_is_refused_even_with_existing_credentials() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let elsewhere = fixture.path("elsewhere");
    ensure_private_dir(&elsewhere).expect("create symlink target");
    write_private(
        &elsewhere.join("credentials.json"),
        "{\"credentials\":{\"workerId\":\"AAAAAAAAAAAAAAAA\"}}\n",
    );
    symlink(&elsewhere, home.join("worker")).expect("symlink worker dir");
    let bind = format!("127.0.0.1:{}", free_port());

    let mut entry = fixture.start_with_boundary(
        (&hub_bin, &worker_bin, &cli_bin),
        &home,
        &bind,
        "symlink-worker.log",
        Some("shared"),
    );
    let status = entry.wait_exit(Duration::from_secs(15));
    assert!(
        !status.success(),
        "a symlinked worker/ directory must refuse startup"
    );
    let log = entry.log();
    assert!(
        log.contains("it is a symlink"),
        "the entrypoint refuses the symlink before reading credentials: {log}"
    );
    assert!(
        entry.logged_daemon_pids().is_none(),
        "no daemon starts for a symlinked worker directory: {log}"
    );
    assert!(
        !home.join("hub/hub.lock").exists(),
        "the Hub never starts before the managed path check"
    );
    assert!(
        !elsewhere.join("worker.yaml").exists(),
        "the entrypoint never writes generated configuration through a symlink"
    );
}

#[tokio::test]
async fn an_invalid_mounted_worker_configuration_refuses_startup_before_the_worker() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let worker_dir = home.join("worker");
    ensure_private_dir(&worker_dir).expect("create worker dir");
    write_private(
        &worker_dir.join("credentials.json"),
        "{\"credentials\":{\"workerId\":\"AAAAAAAAAAAAAAAA\"}}\n",
    );
    write_private(&worker_dir.join("worker.yaml"), "unknownKey: true\n");
    let bind = format!("127.0.0.1:{}", free_port());

    let mut entry = fixture.start(
        &hub_bin,
        &worker_bin,
        &cli_bin,
        &home,
        &bind,
        "invalid-worker-config.log",
    );
    let status = entry.wait_exit(Duration::from_secs(15));
    assert!(
        !status.success(),
        "an invalid mounted worker.yaml must refuse startup"
    );
    let log = entry.log();
    assert!(
        log.contains("validating worker configuration"),
        "the entrypoint validates the mounted configuration: {log}"
    );
    assert!(
        !log.contains("starting worker"),
        "the Worker never starts with an invalid configuration: {log}"
    );
    assert!(
        entry.logged_daemon_pids().is_none(),
        "the entrypoint never reaches supervision: {log}"
    );
    assert!(
        !home.join("worker/worker.lock").exists(),
        "the Worker never acquires its instance lock"
    );
}
