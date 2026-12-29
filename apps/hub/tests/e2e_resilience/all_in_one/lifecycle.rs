//! Startup and recovery scenarios: first Task completion, recovery of a paired but
//! unapproved Worker, a separately enrolled Worker staying pending, and restart convergence.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use protocol::ensure_private_dir;

use super::entrypoint::{
    enroll_extra_worker, pid_alive, signal_process, submit_shell_task, wait_worker_approved,
    Fixture,
};
use crate::fixtures::write_worker_yaml;
use crate::harness::{
    binaries, cli, enroll_and_pair, free_port, shutdown, start_hub_retrying, ChildGuard,
};

#[tokio::test]
async fn a_fresh_install_reaches_a_completed_first_task() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let bind = format!("127.0.0.1:{}", free_port());

    let mut entry = fixture.start(&hub_bin, &worker_bin, &cli_bin, &home, &bind, "fresh.log");
    let local_id = wait_worker_approved(&entry, &cli_bin, &home, "the local worker approved");

    // A Task requiring a registered capability can run on the default `process` Executor.
    let registered = entry
        .cli(
            &cli_bin,
            &home,
            &[
                "--json",
                "create",
                "capability:shell",
                "--description",
                "local shell",
            ],
        )
        .expect("the Hub issued the Admin capability list");
    assert_eq!(registered["capability"]["name"], "shell", "{registered}");
    let task = entry
        .poll(
            &cli_bin,
            &home,
            "the first task's submission",
            Duration::from_secs(10),
            |_| submit_shell_task(&entry, &cli_bin, &home, "first-task"),
        )
        .to_owned();
    entry.poll(
        &cli_bin,
        &home,
        "the first task to finish",
        Duration::from_secs(30),
        |run| {
            let shown = run(&["--json", "show", &task])?;
            (shown["task"]["status"].as_str()? == "finished").then_some(())
        },
    );
    let shown = entry
        .cli(&cli_bin, &home, &["--json", "show", &task])
        .expect("task show");
    assert_eq!(
        shown["task"]["claimedWorkerId"].as_str(),
        Some(local_id.as_str()),
        "claimed by the local worker: {shown}"
    );

    // A wrapper can exit successfully while its child keeps serving. Compare against
    // the real daemon lock owners and check that both were reaped on shutdown.
    let (hub_pid, worker_pid) = entry.daemon_pids(Duration::from_secs(10));
    for (name, pid) in [("hub", hub_pid), ("worker", worker_pid)] {
        let lock = std::fs::read_to_string(home.join(format!("{name}/{name}.lock"))).unwrap();
        assert_eq!(
            lock.trim(),
            pid.to_string(),
            "the entrypoint supervises {name} directly"
        );
    }
    entry.stop();
    assert!(!super::entrypoint::pid_alive(hub_pid));
    assert!(!super::entrypoint::pid_alive(worker_pid));
}

/// Recover the local Worker from a genuine "paired, but never approved or applied" state.
///
/// The fixture uses the product's own Hub, CLI, and Worker pairing, then stops the Hub;
/// the entrypoint must recover that exact identity from the persistent data directory.
/// Every precondition is asserted before the entrypoint runs, which replaces the old race
/// where a kill could land after the Worker had already converged.
#[tokio::test]
async fn the_entrypoint_converges_a_paired_worker_left_unapproved() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let (mut hub, port) = start_hub_retrying(&hub_bin, &home).await;
    let bind = format!("127.0.0.1:{port}");

    // Pair a local Worker into the directory the entrypoint will use, then stop the Hub so
    // the entrypoint binds the same port and opens the same database.
    let worker_id = {
        let hub_url = format!("http://127.0.0.1:{port}");
        let admin = cli(&cli_bin, &home, &hub_url);
        enroll_and_pair(&admin, &worker_bin, &home, &hub_url);

        let credentials = home.join("worker/credentials.json");
        let document = std::fs::read_to_string(&credentials).expect("pairing wrote credentials");
        let parsed: serde_json::Value = serde_json::from_str(&document).expect("credentials");
        let worker_id = parsed["credentials"]["workerId"]
            .as_str()
            .expect("the credential names a worker")
            .to_owned();

        // The interrupted-state preconditions, stated explicitly while the Hub is up.
        let list = admin.run(&["--json", "list", "workers"]);
        assert_eq!(
            list["workers"].as_array().map(Vec::len),
            Some(1),
            "exactly one Worker is enrolled before the entrypoint runs"
        );
        let detail = admin.run(&["--json", "show", &format!("worker:{worker_id}")]);
        assert_eq!(detail["worker"]["approval"], "pending", "{detail}");
        assert!(
            detail["worker"]["inventory"].is_null(),
            "the Worker never connected, so nothing was reported: {detail}"
        );
        let policies = admin.run(&["--json", "show", "policy"]);
        assert_eq!(policies["requireWorkerApproval"], true);
        assert!(
            !home.join("worker/worker.yaml").exists(),
            "the entrypoint still owns writing the default worker configuration"
        );

        shutdown(&mut hub.0, "the fixture hub");
        worker_id
    };

    let mut entry = fixture.start(
        &hub_bin,
        &worker_bin,
        &cli_bin,
        &home,
        &bind,
        "recovered.log",
    );
    let recovered_id =
        wait_worker_approved(&entry, &cli_bin, &home, "recovery of the paired worker");
    assert_eq!(
        recovered_id, worker_id,
        "the entrypoint recovers the credential-bound identity"
    );
    let list = entry
        .cli(&cli_bin, &home, &["--json", "list", "workers"])
        .expect("workers list");
    assert_eq!(
        list["workers"].as_array().map(Vec::len),
        Some(1),
        "the entrypoint enrolls no additional Worker"
    );
    let detail = entry
        .cli(
            &cli_bin,
            &home,
            &["--json", "show", &format!("worker:{worker_id}")],
        )
        .expect("workers show");
    assert_eq!(detail["worker"]["approval"], "approved", "{detail}");
    assert!(
        !detail["worker"]["inventory"].is_null(),
        "the recovered Worker reports its inventory: {detail}"
    );
    let policies = entry
        .cli(&cli_bin, &home, &["--json", "show", "policy"])
        .expect("policy show");
    assert_eq!(policies["requireWorkerApproval"], true);

    entry.stop();
}

/// A paired Worker is approved only once it actually reports an inventory object.
///
/// Before the Worker connects, `show worker:<id>` carries `"inventory":null`; matching the
/// bare key would approve the Worker on that placeholder. Gate the Worker daemon while the
/// entrypoint polls, then release it and observe approval.
#[tokio::test]
async fn the_entrypoint_waits_for_a_reported_inventory_before_approving() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let bind = format!("127.0.0.1:{}", free_port());

    let release = fixture.path("release-worker");
    let gated_worker = fixture.path("gated-worker.sh");
    std::fs::write(
        &gated_worker,
        format!(
            "#!/bin/sh\nwhile [ ! -f '{}' ]; do sleep 0.1; done\nexec '{}' \"$@\"\n",
            release.display(),
            worker_bin.display()
        ),
    )
    .expect("write gated worker wrapper");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&gated_worker, std::fs::Permissions::from_mode(0o755))
            .expect("gated worker wrapper executable");
    }

    let mut entry = fixture.start(
        &hub_bin,
        &gated_worker,
        &cli_bin,
        &home,
        &bind,
        "inventory.log",
    );
    let worker_id = entry.poll(
        &cli_bin,
        &home,
        "the paired local worker",
        Duration::from_secs(30),
        |run| {
            let list = run(&["--json", "list", "workers"])?;
            let worker = list["workers"].as_array()?.first()?.clone();
            Some(worker["workerId"].as_str()?.to_owned())
        },
    );

    // Let the entrypoint's approval loop pass several times while the Worker is still
    // absent and its inventory is the `null` placeholder.
    std::thread::sleep(Duration::from_secs(2));
    let detail = entry
        .cli(
            &cli_bin,
            &home,
            &["--json", "show", &format!("worker:{worker_id}")],
        )
        .expect("worker show");
    assert!(
        detail["worker"]["inventory"].is_null(),
        "the Worker has not reported an inventory yet: {detail}"
    );
    assert_eq!(
        detail["worker"]["approval"], "pending",
        "the entrypoint must not approve on the null inventory placeholder: {detail}"
    );
    assert!(
        !entry.log().contains("approved the local worker"),
        "the entrypoint must wait for a reported inventory:\n{}",
        entry.log()
    );

    std::fs::write(&release, b"release").expect("release the gated Worker");
    let approved_id = wait_worker_approved(&entry, &cli_bin, &home, "the worker approved");
    assert_eq!(approved_id, worker_id);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !entry.log().contains("approved the local worker") {
        assert!(
            std::time::Instant::now() < deadline,
            "the entrypoint logs its approval:\n{}",
            entry.log()
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    entry.stop();
}

#[tokio::test]
async fn a_separately_enrolled_worker_connects_but_stays_pending() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let bind = format!("127.0.0.1:{}", free_port());

    let mut entry = fixture.start(&hub_bin, &worker_bin, &cli_bin, &home, &bind, "other.log");
    let local_id = wait_worker_approved(&entry, &cli_bin, &home, "the local worker approved");

    // Pair a second Worker into its own home and actually run its daemon.
    let other_home = fixture.path("other-home");
    ensure_private_dir(&other_home).expect("create other home");
    let other_id = enroll_extra_worker(&entry, &cli_bin, &other_home);
    assert_ne!(other_id, local_id);
    let worker_yaml = format!(
        "hub: '{}'\nslots: 1\ncapabilities: [shell]\nexecutors:\n  - {{kind: process, path: /bin/sh, args: ['-c', 'true']}}\n",
        entry.hub_url
    );
    write_worker_yaml(&other_home, &worker_yaml);
    let _other_daemon = ChildGuard(
        Command::new(&worker_bin)
            .env("MYRLET_HOME", &other_home)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn the other worker daemon"),
    );

    // The other Worker connects and reports inventory, yet stays pending and unapplied.
    let (other, _) = entry.poll(
        &cli_bin,
        &home,
        "the other worker online and reporting",
        Duration::from_secs(30),
        |run| {
            let list = run(&["--json", "list", "workers"])?;
            let worker = list["workers"]
                .as_array()?
                .iter()
                .find(|w| w["workerId"].as_str() == Some(other_id.as_str()))?
                .clone();
            worker["online"].as_bool()?.then_some((worker, ()))
        },
    );
    assert_eq!(other["approval"], "pending", "other: {other}");
    let other_detail = entry
        .cli(
            &cli_bin,
            &home,
            &["--json", "show", &format!("worker:{other_id}")],
        )
        .expect("other show");
    assert!(
        !other_detail["worker"]["inventory"].is_null(),
        "the other worker reported inventory: {other_detail}"
    );

    entry.stop();
}

#[tokio::test]
async fn the_entrypoint_converges_its_local_worker_on_fresh_boot_and_restart() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let bind = format!("127.0.0.1:{}", free_port());

    // --- Fresh install -------------------------------------------------------
    let mut entry = fixture.start(&hub_bin, &worker_bin, &cli_bin, &home, &bind, "main.log");
    let local_id = wait_worker_approved(&entry, &cli_bin, &home, "the local worker approved");
    let detail = entry
        .cli(
            &cli_bin,
            &home,
            &["--json", "show", &format!("worker:{local_id}")],
        )
        .expect("workers show");
    assert!(
        !detail["worker"]["inventory"].is_null(),
        "the local worker reports its inventory: {detail}"
    );
    let policies = entry
        .cli(&cli_bin, &home, &["--json", "show", "policy"])
        .expect("policy show");
    assert_eq!(policies["requireWorkerApproval"], true);
    let creds = std::fs::read_to_string(home.join("worker/credentials.json"))
        .expect("credentials written by the entrypoint");
    assert!(
        creds.contains(&local_id),
        "credentials name the local worker"
    );

    entry.stop();

    // --- Restart on the same persistent data directory -----------------------
    // The identity is recovered from the credential file, not re-paired: the restart
    // converges the very Worker whose credentials already exist, and enrolls no second one.
    let mut restarted = fixture.start(&hub_bin, &worker_bin, &cli_bin, &home, &bind, "resumed.log");
    let restarted_id = wait_worker_approved(&restarted, &cli_bin, &home, "restart convergence");
    assert_eq!(restarted_id, local_id, "restart reuses the paired identity");
    let list = restarted
        .cli(&cli_bin, &home, &["--json", "list", "workers"])
        .expect("workers list");
    assert_eq!(
        list["workers"].as_array().map(Vec::len),
        Some(1),
        "the restart does not enrol another Worker"
    );
    let policies = restarted
        .cli(&cli_bin, &home, &["--json", "show", "policy"])
        .expect("policy show");
    assert_eq!(policies["requireWorkerApproval"], true);

    restarted.stop();
}

/// The all-in-one entrypoint never invents the shared-root acknowledgement.
#[tokio::test]
async fn an_unset_execution_boundary_refuses_the_all_in_one_startup() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let bind = format!("127.0.0.1:{}", free_port());

    let mut entry = fixture.start_with_boundary(
        (&hub_bin, &worker_bin, &cli_bin),
        &home,
        &bind,
        "unset.log",
        None,
    );
    let status = entry.wait_exit(Duration::from_secs(15));
    assert!(!status.success(), "an unset boundary must refuse startup");
    let log = entry.log();
    assert!(
        log.contains("MYRLET_WORKER_EXECUTION_BOUNDARY must be set"),
        "the entrypoint names the missing opt-in: {log}"
    );
    assert!(
        entry.logged_daemon_pids().is_none(),
        "no daemon starts before the acknowledgement: {log}"
    );
    assert!(
        !home.join("worker/control.sock").exists(),
        "a refused deployment never reaches the Worker control channel"
    );
}

/// An explicit, empty or unsupported value is never treated as consent.
#[tokio::test]
async fn an_unsupported_execution_boundary_refuses_the_all_in_one_startup() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    for value in ["", "isolated", "Shared"] {
        let fixture = Fixture::new();
        let home = fixture.home();
        let bind = format!("127.0.0.1:{}", free_port());

        let mut entry = fixture.start_with_boundary(
            (&hub_bin, &worker_bin, &cli_bin),
            &home,
            &bind,
            "unsupported.log",
            Some(value),
        );
        let status = entry.wait_exit(Duration::from_secs(15));
        assert!(
            !status.success(),
            "{value:?} must refuse the all-in-one startup"
        );
        let log = entry.log();
        assert!(
            log.contains("MYRLET_WORKER_EXECUTION_BOUNDARY must be"),
            "{value:?}: {log}"
        );
    }
}

/// The entrypoint refuses a symlinked managed directory instead of writing through it.
#[tokio::test]
async fn a_symlinked_hub_directory_is_refused() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let elsewhere = fixture.path("elsewhere");
    std::fs::create_dir(&elsewhere).expect("elsewhere");
    // Replace the managed hub/ directory with a symlink to another location.
    std::os::unix::fs::symlink(&elsewhere, home.join("hub")).expect("symlink");
    let bind = format!("127.0.0.1:{}", free_port());

    let mut entry = fixture.start_with_boundary(
        (&hub_bin, &worker_bin, &cli_bin),
        &home,
        &bind,
        "symlink.log",
        Some("shared"),
    );
    let status = entry.wait_exit(Duration::from_secs(15));
    assert!(
        !status.success(),
        "a symlinked hub/ directory must refuse startup"
    );
    let log = entry.log();
    assert!(
        log.contains("it is a symlink"),
        "the entrypoint names the symlinked path: {log}"
    );
    assert!(
        entry.logged_daemon_pids().is_none(),
        "no daemon starts for a symlinked managed directory: {log}"
    );
}

/// A fresh first boot writes its generated configuration as the service identity, not root.
#[tokio::test]
async fn generated_configuration_is_owned_by_the_service_identity() {
    use std::os::unix::fs::MetadataExt;
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let bind = format!("127.0.0.1:{}", free_port());
    let mut entry = fixture.start(&hub_bin, &worker_bin, &cli_bin, &home, &bind, "owner.log");
    wait_worker_approved(&entry, &cli_bin, &home, "the local worker approved");

    // The running user owns every generated service file (there is no second identity in a
    // test run, so this is the entrypoint never using a privileged writer).
    for path in [
        home.join("hub/hub.yaml"),
        home.join("worker/worker.yaml"),
        home.join("worker/credentials.json"),
    ] {
        let metadata = std::fs::metadata(&path).expect("generated file");
        // SAFETY: geteuid takes no arguments and only reads the process credential.
        let euid = unsafe { libc::geteuid() };
        assert_eq!(
            metadata.uid(),
            euid,
            "{} is owned by the invoking service identity",
            path.display()
        );
        assert_eq!(
            metadata.mode() & 0o077,
            0,
            "{} is owner-only",
            path.display()
        );
    }
    entry.stop();
}

#[tokio::test]
async fn sigint_stops_both_daemons_and_exits_cleanly() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let bind = format!("127.0.0.1:{}", free_port());

    let mut entry = fixture.start(&hub_bin, &worker_bin, &cli_bin, &home, &bind, "sigint.log");
    wait_worker_approved(&entry, &cli_bin, &home, "the local worker approved");
    let (hub_pid, worker_pid) = entry.daemon_pids(Duration::from_secs(10));
    let entrypoint_pid = entry.child.as_ref().expect("entrypoint running").id();

    assert!(
        signal_process(entrypoint_pid, libc::SIGINT),
        "send SIGINT to the entrypoint"
    );
    let status = entry.wait_exit(Duration::from_secs(15));
    assert!(status.success(), "SIGINT exits cleanly: {status}");
    let deadline = Instant::now() + Duration::from_secs(5);
    while (pid_alive(hub_pid) || pid_alive(worker_pid)) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!pid_alive(hub_pid), "the Hub was stopped and reaped");
    assert!(!pid_alive(worker_pid), "the Worker was stopped and reaped");
    assert!(
        entry.log().contains("shutdown signal received"),
        "the shutdown trap handled SIGINT: {}",
        entry.log()
    );
}
