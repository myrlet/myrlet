//! Owner CLI downloads confirmed Artifacts from a real Hub after the producing Worker
//! disconnects. The Producer registers one binary and one zero-byte Artifact through the
//! real `myrlet` CLI over the Worker control socket.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::json;

use crate::fixtures::{clear_trust_gates, show_status, submit_task};
use crate::harness::{
    binaries, cli, enroll_and_pair, poll, register_capability, run_worker, shutdown, spawn_daemon,
    start_hub, worker_json, write_script, SHARED_BOUNDARY,
};

/// Exact bytes the binary Artifact must round-trip: NUL and a non-UTF-8 byte prove binary
/// handling rather than text-only copying.
const PAYLOAD: &[u8] = b"artifact\0bytes\xff\n";

fn deliver_yaml(hub_url: &str, script: &Path) -> String {
    format!(
        "hub: '{hub_url}'\nslots: 1\ncapabilities: [shell]\nexecutors:\n  - kind: process\n    path: '{}'\n",
        script.display()
    )
}

fn stray_temporary_files(directory: &Path) -> Vec<String> {
    std::fs::read_dir(directory)
        .expect("read download directory")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".myrlet-download-"))
        .collect()
}

/// The Owner reads confirmed Artifacts from the Hub after the Worker process is gone.
#[tokio::test]
async fn owner_cli_downloads_confirmed_artifacts_after_the_worker_disconnects() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).expect("create home");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let owner = cli(&cli_bin, &home, &hub_url);
    register_capability(&owner, "shell");
    enroll_and_pair(&owner, &worker_bin, &home, &hub_url);

    let binary_file = directory.path().join("report.bin");
    let empty_file = directory.path().join("empty.bin");
    let script = format!(
        r#"#!/bin/sh
task=""
while IFS= read -r line; do
  case "$line" in
    'Run myrlet context '*) task="${{line#Run myrlet context }}"; task="${{task%.}}" ;;
  esac
done
umask 077
printf 'artifact\000bytes\377\n' > '{binary}'
'{cli}' --json attach "$task" '{binary}' >/dev/null
: > '{empty}'
'{cli}' --json attach "$task" '{empty}' >/dev/null
"#,
        cli = cli_bin.display(),
        binary = binary_file.display(),
        empty = empty_file.display(),
    );
    let script_path = write_script(directory.path(), "deliver.sh", &script);
    myrlet_protocol::write_private_file_atomic(
        &home.join("worker/worker.yaml"),
        deliver_yaml(&hub_url, &script_path).as_bytes(),
    )
    .expect("write worker.yaml");
    run_worker(&worker_bin, &home, &["check-config"]);

    let mut worker_guard = spawn_daemon(
        &worker_bin,
        &[("MYRLET_HOME", home.to_str().unwrap()), SHARED_BOUNDARY],
    );
    poll("the worker to come online", Duration::from_secs(10), || {
        let listed = owner.run(&["--json", "list", "workers"]);
        (listed["workers"][0]["online"] == json!(true)).then_some(())
    });
    clear_trust_gates(&owner);

    let task = submit_task(
        &owner,
        "download-1",
        "Download artifacts",
        "Publish outputs",
        "shell",
        None,
    );
    let shown = poll("the deliverable to settle", Duration::from_secs(20), || {
        let shown = owner.run(&["--json", "show", &task]);
        let deliverable = &shown["task"]["deliverable"];
        (show_status(&shown) == "finished"
            && deliverable["artifacts"]
                .as_array()
                .is_some_and(|artifacts| artifacts.len() == 2))
        .then_some(shown)
    });
    let artifacts = shown["task"]["deliverable"]["artifacts"]
        .as_array()
        .expect("artifact metadata")
        .clone();
    let binary = artifacts
        .iter()
        .find(|artifact| artifact["name"] == json!("report.bin"))
        .expect("the binary Artifact");
    let empty = artifacts
        .iter()
        .find(|artifact| artifact["name"] == json!("empty.bin"))
        .expect("the zero-byte Artifact");
    let binary_id = binary["id"]
        .as_str()
        .expect("binary Artifact ID")
        .to_owned();
    let empty_id = empty["id"].as_str().expect("empty Artifact ID").to_owned();
    assert_eq!(binary["sizeBytes"], json!(PAYLOAD.len() as u64));
    assert_eq!(
        binary["sha256"],
        json!(myrlet_protocol::sha256_hex(PAYLOAD))
    );
    assert_eq!(empty["sizeBytes"], json!(0));
    assert_eq!(empty["sha256"], json!(myrlet_protocol::sha256_hex(b"")));

    // Promote the producing Worker so its own credential is an Owner credential; the
    // credential outlives the process.
    let worker_id = worker_json(&owner)["workerId"]
        .as_str()
        .expect("worker id")
        .to_owned();
    owner.run(&[
        "--json",
        "update",
        &format!("worker:{worker_id}"),
        "--permission-tier",
        "owner",
    ]);

    // The producing Worker is gone before the Owner retrieves anything.
    shutdown(&mut worker_guard.0, "worker");
    poll(
        "the worker to be observed offline",
        Duration::from_secs(10),
        || {
            let listed = owner.run(&["--json", "list", "workers"]);
            (listed["workers"][0]["online"] == json!(false)).then_some(())
        },
    );

    let downloads = directory.path().join("downloads");
    std::fs::create_dir_all(&downloads).expect("create download directory");

    // The binary Artifact round-trips exactly and reports the verified receipt.
    let binary_output = downloads.join("report.bin");
    let receipt = owner.run(&[
        "--json",
        "download",
        &task,
        &binary_id,
        "--output",
        binary_output.to_str().unwrap(),
    ]);
    assert_eq!(receipt["taskId"], json!(task));
    assert_eq!(receipt["artifactId"], json!(binary_id));
    assert_eq!(receipt["output"], json!(binary_output.to_str().unwrap()));
    assert_eq!(receipt["sizeBytes"], json!(PAYLOAD.len() as u64));
    assert_eq!(
        receipt["sha256"],
        json!(myrlet_protocol::sha256_hex(PAYLOAD))
    );
    assert_eq!(
        std::fs::read(&binary_output).expect("downloaded bytes"),
        PAYLOAD
    );

    // Zero-byte Artifacts are valid downloads too.
    let empty_output = downloads.join("empty.bin");
    let receipt = owner.run(&[
        "--json",
        "download",
        &task,
        &empty_id,
        "--output",
        empty_output.to_str().unwrap(),
    ]);
    assert_eq!(receipt["sizeBytes"], json!(0));
    assert_eq!(receipt["sha256"], json!(myrlet_protocol::sha256_hex(b"")));
    assert_eq!(
        std::fs::read(&empty_output).expect("downloaded empty bytes"),
        Vec::<u8>::new()
    );

    // An existing destination is never replaced, and no partial file is published.
    let kept = downloads.join("kept.bin");
    std::fs::write(&kept, b"keep me").expect("seed destination");
    let failed = owner.try_run(&[
        "--json",
        "download",
        &task,
        &binary_id,
        "--output",
        kept.to_str().unwrap(),
    ]);
    assert!(
        !failed.status.success(),
        "an existing destination must fail"
    );
    assert_eq!(std::fs::read(&kept).expect("kept bytes"), b"keep me");
    assert!(
        String::from_utf8_lossy(&failed.stderr).contains("already exists"),
        "{}",
        String::from_utf8_lossy(&failed.stderr)
    );

    // A wrong Artifact ID and a missing Task both fail without publishing a file.
    let wrong_output = downloads.join("wrong.bin");
    let failed = owner.try_run(&[
        "--json",
        "download",
        &task,
        "art_00000000000000000000000000000000",
        "--output",
        wrong_output.to_str().unwrap(),
    ]);
    assert!(!failed.status.success(), "an unknown Artifact must fail");
    assert!(!wrong_output.exists());

    let missing_output = downloads.join("missing.bin");
    let failed = owner.try_run(&[
        "--json",
        "download",
        "task_missing",
        &binary_id,
        "--output",
        missing_output.to_str().unwrap(),
    ]);
    assert!(!failed.status.success(), "a missing Task must fail");
    assert!(!missing_output.exists());

    // The same bytes are retrievable with the producing Worker's Owner-tier credential,
    // through the normal CLI credential lookup and without an Admin token.
    let owner_home = directory.path().join("owner-home");
    myrlet_protocol::ensure_private_dir(&owner_home).expect("create owner home");
    myrlet_protocol::ensure_private_dir(&owner_home.join("worker"))
        .expect("create owner worker dir");
    myrlet_protocol::write_private_file_atomic(
        &owner_home.join("worker/credentials.json"),
        &std::fs::read(home.join("worker/credentials.json")).expect("worker credential"),
    )
    .expect("copy worker credential");
    let owner_output = downloads.join("owner-credential.bin");
    let output = Command::new(&cli_bin)
        .args([
            "--json",
            "download",
            &task,
            &binary_id,
            "--output",
            owner_output.to_str().unwrap(),
        ])
        .env("MYRLET_HOME", &owner_home)
        .env("MYRLET_HUB_URL", &hub_url)
        .stdin(Stdio::null())
        .output()
        .expect("run owner cli");
    assert!(
        output.status.success(),
        "the Owner credential must download after the Worker exits: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read(&owner_output).expect("owner-downloaded bytes"),
        PAYLOAD
    );

    assert!(
        stray_temporary_files(&downloads).is_empty(),
        "failed attempts must clean up their temporary files"
    );

    shutdown(&mut hub_guard.0, "hub");
}
