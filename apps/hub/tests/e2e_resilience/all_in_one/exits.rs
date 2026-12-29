//! Unexpected daemon exits: when either the Hub or the Worker dies, the entrypoint must
//! stop the other daemon, exit non-zero, and leave nothing behind.

use std::time::{Duration, Instant};

use super::entrypoint::{pid_alive, signal_process, wait_worker_approved, Fixture};
use crate::harness::{binaries, free_port};

#[tokio::test]
async fn an_unexpected_worker_exit_stops_the_hub_and_fails() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let bind = format!("127.0.0.1:{}", free_port());

    let mut entry = fixture.start(
        &hub_bin,
        &worker_bin,
        &cli_bin,
        &home,
        &bind,
        "worker-dies.log",
    );
    wait_worker_approved(&entry, &cli_bin, &home, "the local worker approved");
    let (hub_pid, worker_pid) = entry.daemon_pids(Duration::from_secs(10));

    assert!(signal_process(worker_pid, libc::SIGKILL), "kill the worker");

    let status = entry.wait_exit(Duration::from_secs(15));
    assert!(
        !status.success(),
        "an unexpected daemon exit fails: {status}"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while pid_alive(hub_pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!pid_alive(hub_pid), "the Hub was stopped and reaped");
    assert!(entry.log().contains("a Myrlet daemon exited unexpectedly"));
}

#[tokio::test]
async fn an_unexpected_hub_exit_stops_the_worker_and_fails() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let bind = format!("127.0.0.1:{}", free_port());

    let mut entry = fixture.start(
        &hub_bin,
        &worker_bin,
        &cli_bin,
        &home,
        &bind,
        "hub-dies.log",
    );
    wait_worker_approved(&entry, &cli_bin, &home, "the local worker approved");
    let (hub_pid, worker_pid) = entry.daemon_pids(Duration::from_secs(10));

    assert!(signal_process(hub_pid, libc::SIGKILL), "kill the hub");

    let status = entry.wait_exit(Duration::from_secs(15));
    assert!(
        !status.success(),
        "an unexpected daemon exit fails: {status}"
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while pid_alive(worker_pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!pid_alive(worker_pid), "the Worker was stopped and reaped");
}

#[tokio::test]
async fn an_unexpected_clean_worker_exit_still_stops_the_hub_and_fails() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let bind = format!("127.0.0.1:{}", free_port());

    let mut entry = fixture.start(
        &hub_bin,
        &worker_bin,
        &cli_bin,
        &home,
        &bind,
        "worker-clean-exit.log",
    );
    wait_worker_approved(&entry, &cli_bin, &home, "the local worker approved");
    let (hub_pid, worker_pid) = entry.daemon_pids(Duration::from_secs(10));

    assert!(
        signal_process(worker_pid, libc::SIGTERM),
        "stop the worker cleanly"
    );

    let status = entry.wait_exit(Duration::from_secs(15));
    assert!(
        !status.success(),
        "an unexpected clean worker exit still fails: {status}"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while pid_alive(hub_pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!pid_alive(hub_pid), "the Hub was stopped and reaped");
    assert!(entry.log().contains("a Myrlet daemon exited unexpectedly"));
}
