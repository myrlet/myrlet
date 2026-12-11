//! Cross-process Worker resource metric acceptance: the real Worker samples its execution
//! boundary under controlled load, reports through its current connection, and the Hub
//! keeps serving the accepted history locally while the Worker or the Hub restarts.
//!
//! The fixed 10-second cadence makes this scenario deliberately slower than the Task
//! scenarios; every wait is bounded and observes a real process or persisted spool file.
//!
//! Resource sampling reads Linux `/proc` and cgroup counters, so this scenario runs on
//! Linux only; non-Linux platforms report no CPU usage by design.

#![cfg(target_os = "linux")]

use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{json, Value};

use crate::fixtures::clear_trust_gates;
use crate::harness::{
    binaries, cli, enroll_and_pair, free_port, hub_url, poll, run_cli_once, shutdown, spawn_daemon,
    start_hub_on_port, worker_json, ChildGuard, Cli, ADMIN_TOKEN, SHARED_BOUNDARY,
};

fn worker_yaml(hub_url: &str) -> String {
    format!(
        "hub: '{hub_url}'\nslots: 1\nexecutors:\n  - kind: process\n    path: /bin/sh\n    args: ['-c', 'true']\n"
    )
}

/// One busy shell loop on its own process, killed when the guard drops.
fn spawn_cpu_load() -> ChildGuard {
    ChildGuard(
        Command::new("/bin/sh")
            .args(["-c", "while :; do :; done"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn the controlled CPU load"),
    )
}

fn latest_sample(cli: &Cli<'_>) -> Value {
    worker_json(cli)["metrics"]["latest"].clone()
}

/// Read one Worker's bounded Hub-local metric history over the last hour.
async fn history(hub_url: &str, worker_id: &str) -> Value {
    let now = protocol::now_ms();
    let response = reqwest::Client::new()
        .get(format!(
            "{hub_url}/v1/workers/{worker_id}/metrics/history?fromMs={}&toMs={}&limit=1000",
            now - 60 * 60 * 1_000,
            now + 1_000
        ))
        .bearer_auth(ADMIN_TOKEN)
        .send()
        .await
        .expect("read Hub-local metric history");
    assert!(
        response.status().is_success(),
        "history status {}",
        response.status()
    );
    response.json().await.expect("history json")
}

#[tokio::test]
async fn a_real_worker_samples_under_load_and_replays_across_restarts() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    protocol::ensure_private_dir(&home).expect("create home");
    let home_env = home.to_str().expect("utf-8 home");
    let port = free_port();
    let url = hub_url(port);
    let mut hub = start_hub_on_port(&hub_bin, &home, port).await;
    let admin = cli(&cli_bin, &home, &url);

    enroll_and_pair(&admin, &worker_bin, &home, &url);
    protocol::write_private_file_atomic(
        &home.join("worker/worker.yaml"),
        worker_yaml(&url).as_bytes(),
    )
    .expect("write worker.yaml");
    run_cli_once(&cli_bin, &home, &["check", "config"]);
    let mut worker = spawn_daemon(&worker_bin, &[("MYRLET_HOME", home_env), SHARED_BOUNDARY]);
    poll("the worker to come online", Duration::from_secs(15), || {
        (worker_json(&admin)["online"] == json!(true)).then_some(())
    });
    clear_trust_gates(&admin);
    let worker_id = worker_json(&admin)["workerId"]
        .as_str()
        .expect("worker id")
        .to_owned();

    // 1. The background task samples and reports on its own: no browser or client exists.
    let first = poll(
        "the worker's first metric sample to reach the Hub",
        Duration::from_secs(30),
        || {
            let worker = worker_json(&admin);
            let latest = &worker["metrics"]["latest"];
            (latest["sampleSeq"].as_u64().unwrap_or(0) >= 1
                && worker["metrics"]["freshness"] == json!("fresh"))
            .then(|| latest.clone())
        },
    );
    assert_eq!(first["cpu"]["usageCores"], Value::Null);

    // 2. Controlled load: one busy loop runs across the next full measurement window. The
    //    sample that rates it must be fresh at the Hub and report roughly one busy core.
    let load = spawn_cpu_load();
    let loaded = poll(
        "a fresh nonzero CPU sample while one core is busy",
        Duration::from_secs(30),
        || {
            let worker = worker_json(&admin);
            let latest = &worker["metrics"]["latest"];
            let usage = latest["cpu"]["usageCores"].as_f64();
            (latest["sampleSeq"].as_u64().unwrap_or(0) >= 2
                && usage.is_some_and(|usage| usage > 0.2)
                && worker["metrics"]["freshness"] == json!("fresh"))
            .then(|| latest.clone())
        },
    );
    drop(load);

    let seq_under_load = loaded["sampleSeq"].as_u64().expect("loaded sampleSeq");
    let interval_ms = loaded["intervalMs"].as_u64().expect("intervalMs");
    assert!(
        (5_000..=60_000).contains(&interval_ms),
        "the loaded sample reports its real measurement window: {interval_ms}"
    );
    assert!(
        ["container", "vm", "host"].contains(&loaded["scope"].as_str().unwrap_or("")),
        "the sample names its execution boundary: {loaded}"
    );

    // 3. Stop the Worker. The Hub still serves the accepted latest sample and history from
    //    its own database, with no Worker connection and no UI client.
    shutdown(&mut worker.0, "worker");
    let offline = worker_json(&admin);
    assert_eq!(offline["online"], json!(false));
    let offline_seq = offline["metrics"]["latest"]["sampleSeq"]
        .as_u64()
        .expect("retained sampleSeq");
    assert!(offline_seq >= seq_under_load);
    assert_eq!(offline["metrics"]["freshness"], json!("fresh"));

    let stored = history(&url, &worker_id).await;
    let samples = stored["samples"].as_array().expect("history samples");
    assert!(samples.len() >= 2, "history: {stored}");
    assert_eq!(
        samples
            .iter()
            .filter_map(|sample| sample["sampleSeq"].as_u64())
            .max(),
        Some(offline_seq)
    );

    // 4. Restart the Hub on the same data root: the retained sample survives.
    shutdown(&mut hub.0, "hub");
    hub = start_hub_on_port(&hub_bin, &home, port).await;
    let after_hub_restart = worker_json(&admin);
    assert_eq!(after_hub_restart["online"], json!(false));
    assert_eq!(
        after_hub_restart["metrics"]["latest"]["sampleSeq"],
        json!(offline_seq)
    );

    // 5. Restart the Worker: its persistent sequence advances rather than resetting.
    worker = spawn_daemon(&worker_bin, &[("MYRLET_HOME", home_env), SHARED_BOUNDARY]);
    poll(
        "the restarted worker to come online",
        Duration::from_secs(15),
        || (worker_json(&admin)["online"] == json!(true)).then_some(()),
    );
    let seq_after_worker_restart = poll(
        "the metric sequence to advance after a Worker restart",
        Duration::from_secs(30),
        || {
            let seq = latest_sample(&admin)["sampleSeq"].as_u64().unwrap_or(0);
            (seq > offline_seq).then_some(seq)
        },
    );

    // 6. Take the Hub down while the Worker keeps sampling. The durable spool must hold the
    //    new sample, and the restarted Hub must receive it when the Worker reconnects.
    shutdown(&mut hub.0, "hub");
    let spool_path = home.join("worker/metrics-spool.json");
    let pending_seq = poll(
        "the worker to spool a sample while the Hub is down",
        Duration::from_secs(30),
        || {
            let bytes = std::fs::read(&spool_path).ok()?;
            let spool: Value = serde_json::from_slice(&bytes).ok()?;
            let newest = spool["samples"]
                .as_array()?
                .iter()
                .filter_map(|sample| sample["sampleSeq"].as_u64())
                .max()?;
            (newest > seq_after_worker_restart).then_some(newest)
        },
    );
    hub = start_hub_on_port(&hub_bin, &home, port).await;
    let replayed = poll(
        "the spooled sample to replay after the Hub restarts",
        Duration::from_secs(45),
        || {
            let seq = latest_sample(&admin)["sampleSeq"].as_u64().unwrap_or(0);
            (seq >= pending_seq).then_some(seq)
        },
    );
    assert!(replayed >= pending_seq);

    // 7. A final Hub restart with the Worker stopped still serves the replayed history.
    shutdown(&mut worker.0, "worker");
    shutdown(&mut hub.0, "hub");
    let _final_hub = start_hub_on_port(&hub_bin, &home, port).await;
    let retained = worker_json(&admin);
    assert_eq!(retained["online"], json!(false));
    assert!(
        retained["metrics"]["latest"]["sampleSeq"]
            .as_u64()
            .unwrap_or(0)
            >= pending_seq
    );
}
