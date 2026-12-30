//! Cross-process stop, upgrade, and crash recovery over the real binaries.
//!
//! These scenarios keep the data root and ports fixed while replacing executable files. They
//! cover the boundaries between process lifetime and durable state: Hub reopen migration,
//! Worker-owned Artifact and archive files, live per-Task shims, and released claims.

use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::Duration;

use rusqlite::Connection;
use serde_json::Value;

use crate::fixtures::{
    clear_trust_gates, round_detail, rounds_page, show, show_status, submit_task, write_worker_yaml,
};
use crate::harness::{
    binaries, cli, enroll_and_pair, hub_url, online, poll, register_capability, shutdown,
    spawn_daemon, start_hub_on_port, start_hub_retrying, worker_json, write_script,
    SHARED_BOUNDARY,
};

const ARTIFACT_BYTES: &[u8] = b"durable artifact\n";
const TASK_RESULT: &str = "# Durable result\n";

const PUBLISH_SCRIPT: &str = r#"#!/bin/sh
set -eu
IFS= read -r line
task="$(basename "$PWD")"
umask 077
printf 'durable artifact\n' > report.bin
MYRLET_HOME='HOME_PATH' 'CLI_PATH' --json attach "$task" "$PWD/report.bin" > attach.json
mkdir -p rounds/1
printf '{"progress":[{"index":1,"title":"durable step","status":"done","estimateMin":1}]}\n' \
  > rounds/1/progress.json
printf '# Durable result\n' > result.md
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"durable output"}]}}\n'
printf '{"type":"result","subtype":"success","is_error":false,"result":"durable result"}\n'
"#;

const SHIM_HARNESS: &str = r#"#!/bin/sh
umask 077
IFS= read -r line
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"before crash"}]}}\n'
while [ ! -f release ]; do sleep 0.05; done
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"after recovery"}]}}\n'
printf '# Crash recovery result\n' > result.md
mkdir -p rounds/1
printf '{"progress":[{"index":1,"title":"recovered after crash","status":"done","estimateMin":1}]}\n' \
  > rounds/1/progress.json
printf '{"type":"result","subtype":"success","is_error":false,"result":"round one result"}\n'
turns=1
while IFS= read -r line; do
  case "$line" in
    *'"type":"user"'*)
      turns=$((turns + 1))
      printf '{"type":"assistant","message":{"content":[{"type":"text","text":"turn %d"}]}}\n' "$turns"
      printf '{"type":"result","subtype":"success","is_error":false,"result":"round %d result"}\n' "$turns"
      ;;
  esac
done
"#;

struct Installation {
    hub: PathBuf,
    worker: PathBuf,
    cli: PathBuf,
    shim: PathBuf,
}

/// Stage an executable installation so an upgrade can atomically replace one binary while
/// daemons keep running from their current paths.
fn stage_installation(directory: &Path, hub: &Path, worker: &Path, cli: &Path) -> Installation {
    protocol::ensure_private_dir(directory).expect("create installation directory");
    let shim_source = hub
        .parent()
        .expect("hub binary directory")
        .join(format!("myrlet-shim{}", std::env::consts::EXE_SUFFIX));
    assert!(
        shim_source.is_file(),
        "build the workspace binaries first: {} is missing",
        shim_source.display()
    );
    let installation = Installation {
        hub: directory.join(format!("hub{}", std::env::consts::EXE_SUFFIX)),
        worker: directory.join(format!("worker{}", std::env::consts::EXE_SUFFIX)),
        cli: directory.join(format!("myrlet{}", std::env::consts::EXE_SUFFIX)),
        shim: directory.join(format!("myrlet-shim{}", std::env::consts::EXE_SUFFIX)),
    };
    for (source, destination) in [
        (hub, &installation.hub),
        (worker, &installation.worker),
        (cli, &installation.cli),
        (shim_source.as_path(), &installation.shim),
    ] {
        install_binary(source, destination);
    }
    installation
}

/// Publish a fresh executable by atomic rename, as a binary upgrade does in place.
fn install_binary(source: &Path, destination: &Path) {
    let temporary = destination.with_extension("next");
    std::fs::copy(source, &temporary).expect("copy executable");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o755))
            .expect("make executable");
    }
    std::fs::rename(&temporary, destination).expect("install executable");
}

fn crash(child: &mut Child, name: &str) {
    child.kill().expect("SIGKILL daemon");
    let status = child.wait().expect("reap killed daemon");
    assert!(!status.success(), "{name} unexpectedly exited cleanly");
}

fn process_alive(pid: u32) -> bool {
    // SAFETY: signal 0 only probes process existence and does not dereference memory.
    let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn group_alive(pgid: i32) -> bool {
    // SAFETY: signal 0 only probes process-group existence.
    let result = unsafe { libc::kill(-pgid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

struct GroupGuard(Option<i32>);

impl Drop for GroupGuard {
    fn drop(&mut self) {
        if let Some(pgid) = self.0.filter(|&id| id > 1 && group_alive(id)) {
            // SAFETY: negative pid targets this test's isolated Harness process group.
            unsafe { libc::kill(-pgid, libc::SIGKILL) };
        }
    }
}

fn publish_script(cli: &Path, home: &Path) -> String {
    PUBLISH_SCRIPT
        .replace("CLI_PATH", &cli.display().to_string())
        .replace("HOME_PATH", &home.display().to_string())
}

fn try_download(
    cli: &crate::harness::Cli<'_>,
    task: &str,
    artifact: Option<&str>,
    output: &Path,
) -> Option<Value> {
    let _ = std::fs::remove_file(output);
    let mut arguments = vec!["--json", "download", task];
    if let Some(artifact) = artifact {
        arguments.push(artifact);
    } else {
        arguments.push("--archive");
    }
    arguments.extend(["--output", output.to_str().expect("UTF-8 output path")]);
    let result = cli.try_run(&arguments);
    result
        .status
        .success()
        .then(|| serde_json::from_slice(&result.stdout).expect("download receipt json"))
}

fn wait_for_download(
    cli: &crate::harness::Cli<'_>,
    task: &str,
    artifact: Option<&str>,
    output: &Path,
) -> Value {
    poll(
        "confirmed download to become available",
        Duration::from_secs(15),
        || try_download(cli, task, artifact, output),
    )
}

fn prepare_reopen_cutover(home: &Path) {
    let database = home.join("hub/hub.sqlite");
    let connection = Connection::open(&database).expect("open stopped Hub database");
    connection
        .execute_batch(
            "CREATE TABLE search_state (value TEXT);
             INSERT INTO search_state VALUES ('legacy');
             CREATE INDEX idx_tasks_space ON tasks(space_id);
             PRAGMA journal_mode = DELETE;",
        )
        .expect("seed legacy schema objects");
    let mode: String = connection
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .expect("read journal mode");
    assert_eq!(mode.to_ascii_lowercase(), "delete");
}

fn assert_reopen_cutover(home: &Path, expected_tasks: i64) {
    let connection = Connection::open(home.join("hub/hub.sqlite")).expect("reopen Hub database");
    let integrity: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("SQLite integrity check");
    assert_eq!(integrity, "ok", "integrity_check must pass");
    let mode: String = connection
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .expect("read journal mode");
    assert_eq!(mode.to_ascii_lowercase(), "wal");
    for object in ["search_state", "idx_tasks_space"] {
        let exists: i64 = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = ?1)",
                [object],
                |row| row.get(0),
            )
            .expect("query schema object");
        assert_eq!(exists, 0, "obsolete schema object {object} must be removed");
    }
    let tasks: i64 = connection
        .query_row("SELECT COUNT(*) FROM tasks", [], |row| row.get(0))
        .expect("count tasks");
    let artifacts: i64 = connection
        .query_row("SELECT COUNT(*) FROM task_artifacts", [], |row| row.get(0))
        .expect("count artifacts");
    let archives: i64 = connection
        .query_row("SELECT COUNT(*) FROM task_archives", [], |row| row.get(0))
        .expect("count archives");
    assert_eq!(tasks, expected_tasks);
    assert_eq!(artifacts, expected_tasks);
    assert_eq!(archives, expected_tasks);
}

fn local_record(home: &Path, task: &str) -> Value {
    serde_json::from_slice(
        &std::fs::read(home.join("worker/tasks").join(task).join("task.json"))
            .expect("read Worker task record"),
    )
    .expect("Worker task record json")
}

#[tokio::test]
async fn stop_upgrade_reopen_keeps_artifacts_archives_and_releases_clean_claim() {
    let (hub, worker, myrlet) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    protocol::ensure_private_dir(&home).expect("create home");
    let installation =
        stage_installation(&directory.path().join("install"), &hub, &worker, &myrlet);

    let (mut hub_guard, port) = start_hub_retrying(&installation.hub, &home).await;
    let url = hub_url(port);
    let admin = cli(&installation.cli, &home, &url);
    register_capability(&admin, "shell");
    enroll_and_pair(&admin, &installation.worker, &home, &url);
    let script = write_script(
        directory.path(),
        "publish.sh",
        &publish_script(&installation.cli, &home),
    );
    write_worker_yaml(
        &home,
        &format!(
            "hub: '{url}'\nslots: 1\ncapabilities: [shell]\nexecutors:\n  - kind: claude\n    path: '{}'\n",
            script.display()
        ),
    );
    let envs = [
        ("MYRLET_HOME", home.to_str().expect("home path")),
        SHARED_BOUNDARY,
    ];
    let mut worker_guard = spawn_daemon(&installation.worker, &envs);
    poll("worker online", Duration::from_secs(10), || online(&admin));
    clear_trust_gates(&admin);

    let first = submit_task(
        &admin,
        "upgrade-first",
        "Durable first Task",
        "publish durable files",
        "shell",
        None,
    );
    let shown = poll(
        "first Task to finish with its Artifact",
        Duration::from_secs(20),
        || {
            let shown = show(&admin, &first);
            (show_status(&shown) == "finished"
                && shown["task"]["deliverable"]["artifacts"]
                    .as_array()
                    .is_some_and(|artifacts| artifacts.len() == 1))
            .then_some(shown)
        },
    );
    let artifact = shown["task"]["deliverable"]["artifacts"][0]["id"]
        .as_str()
        .expect("artifact id")
        .to_owned();
    let task_dir = home.join("worker/tasks").join(&first);
    let artifact_before_path = directory.path().join("artifact-before.bin");
    let archive_before_path = directory.path().join("archive-before.bin");
    wait_for_download(&admin, &first, Some(&artifact), &artifact_before_path);
    wait_for_download(&admin, &first, None, &archive_before_path);
    let artifact_before = std::fs::read(&artifact_before_path).expect("read downloaded Artifact");
    let archive_before = std::fs::read(&archive_before_path).expect("read downloaded archive");
    assert_eq!(artifact_before, ARTIFACT_BYTES);
    assert_eq!(
        archive_before,
        std::fs::read(task_dir.join("events.jsonl")).expect("read local Harness stdout")
    );
    poll(
        "first claim to be released",
        Duration::from_secs(10),
        || {
            show(&admin, &first)["task"]["claimReleasedAtMs"]
                .is_number()
                .then_some(())
        },
    );

    shutdown(&mut worker_guard.0, "worker");
    shutdown(&mut hub_guard.0, "hub");
    prepare_reopen_cutover(&home);

    // Replace every executable in the installation while preserving the data root and port.
    for (source, destination) in [
        (&hub, &installation.hub),
        (&worker, &installation.worker),
        (&myrlet, &installation.cli),
        (
            &hub.parent()
                .expect("hub directory")
                .join(format!("myrlet-shim{}", std::env::consts::EXE_SUFFIX)),
            &installation.shim,
        ),
    ] {
        install_binary(source, destination);
    }

    let mut restarted_hub = start_hub_on_port(&installation.hub, &home, port).await;
    let mut restarted_worker = spawn_daemon(&installation.worker, &envs);
    poll("upgraded Worker online", Duration::from_secs(15), || {
        online(&admin)
    });

    let reopened = show(&admin, &first);
    assert_eq!(show_status(&reopened), "finished");
    assert_eq!(
        reopened["task"]["deliverable"]["result"]["markdown"],
        TASK_RESULT
    );
    assert_eq!(
        reopened["task"]["deliverable"]["artifacts"][0]["id"],
        artifact.as_str()
    );
    let artifact_after_path = directory.path().join("artifact-after.bin");
    let archive_after_path = directory.path().join("archive-after.bin");
    let artifact_receipt = wait_for_download(&admin, &first, Some(&artifact), &artifact_after_path);
    let archive_receipt = wait_for_download(&admin, &first, None, &archive_after_path);
    assert_eq!(
        std::fs::read(&artifact_after_path).expect("read upgraded Artifact"),
        artifact_before
    );
    assert_eq!(
        std::fs::read(&archive_after_path).expect("read upgraded archive"),
        archive_before
    );
    assert_eq!(artifact_receipt["artifactId"], artifact.as_str());
    assert_eq!(
        artifact_receipt["sha256"],
        protocol::sha256_hex(ARTIFACT_BYTES)
    );
    assert_eq!(
        archive_receipt["sha256"],
        protocol::sha256_hex(&archive_before)
    );

    let second = submit_task(
        &admin,
        "upgrade-second",
        "Clean post-upgrade claim",
        "publish another file",
        "shell",
        None,
    );
    poll(
        "post-upgrade Task to finish",
        Duration::from_secs(20),
        || (show_status(&show(&admin, &second)) == "finished").then_some(()),
    );
    let second_archive_path = directory.path().join("second-archive.bin");
    wait_for_download(&admin, &second, None, &second_archive_path);
    assert!(
        !std::fs::read(&second_archive_path)
            .expect("read second archive")
            .is_empty(),
        "the post-upgrade Task archive must be confirmed"
    );

    shutdown(&mut restarted_worker.0, "worker");
    shutdown(&mut restarted_hub.0, "hub");
    assert_reopen_cutover(&home, 2);
}

fn submit_manual(cli: &crate::harness::Cli<'_>, key: &str, title: &str) -> String {
    let created = cli.run(&[
        "--json",
        "submit",
        "--idempotency-key",
        key,
        "--title",
        title,
        "--prompt",
        "hold for recovery",
        "--capability",
        "shell",
        "--completion-policy",
        "manual",
    ]);
    assert_eq!(created["status"], "queued", "submit {key}: {created}");
    created["id"].as_str().expect("task id").to_owned()
}

#[tokio::test]
async fn crash_and_upgrade_preserve_shim_claim_and_recover_queued_work() {
    let (hub, worker, myrlet) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    protocol::ensure_private_dir(&home).expect("create home");
    let installation =
        stage_installation(&directory.path().join("install"), &hub, &worker, &myrlet);

    let (mut hub_guard, port) = start_hub_retrying(&installation.hub, &home).await;
    let url = hub_url(port);
    let admin = cli(&installation.cli, &home, &url);
    register_capability(&admin, "shell");
    enroll_and_pair(&admin, &installation.worker, &home, &url);
    let fixture = write_script(directory.path(), "shim-harness.sh", SHIM_HARNESS);
    write_worker_yaml(
        &home,
        &format!(
            "hub: '{url}'\nshutdownTimeoutMs: 5000\nslots: 1\ncapabilities: [shell]\n\
             executors:\n  - kind: claude\n    path: '{}'\n",
            fixture.display()
        ),
    );
    let envs = [
        ("MYRLET_HOME", home.to_str().expect("home path")),
        SHARED_BOUNDARY,
    ];
    let mut worker_guard = spawn_daemon(&installation.worker, &envs);
    poll("worker online", Duration::from_secs(10), || online(&admin));
    clear_trust_gates(&admin);

    let active = submit_manual(&admin, "crash-active", "Active across crashes");
    let task_dir = home.join("worker/tasks").join(&active);
    poll(
        "active Task and shim ready",
        Duration::from_secs(20),
        || {
            let shown = show(&admin, &active);
            (show_status(&shown) == "running"
                && std::fs::read_to_string(task_dir.join("events.jsonl"))
                    .is_ok_and(|events| events.contains("before crash"))
                && task_dir.join("shim.sock").exists())
            .then_some(())
        },
    );
    let worker_id = worker_json(&admin)["workerId"]
        .as_str()
        .expect("worker id")
        .to_owned();
    let claim_before = show(&admin, &active)["task"].clone();
    assert_eq!(claim_before["claimedWorkerId"], worker_id.as_str());
    assert_eq!(claim_before["slotId"], "slot-1");
    assert!(claim_before["claimReleasedAtMs"].is_null());
    let local_before = local_record(&home, &active);
    let execution_ref = local_before["executionRef"]
        .as_str()
        .expect("executionRef")
        .to_owned();
    let pid_group = execution_ref
        .split(':')
        .nth(2)
        .and_then(|value| value.parse::<i32>().ok())
        .expect("process group in executionRef");
    let shim_pid = local_before["shimPid"]
        .as_u64()
        .and_then(|value| u32::try_from(value).ok())
        .expect("shim pid");
    let shim_socket = task_dir.join("shim.sock");
    assert!(pid_group > 1);
    let mut group_guard = GroupGuard(Some(pid_group));
    assert!(group_alive(pid_group));
    assert!(process_alive(shim_pid));

    let queued = submit_task(
        &admin,
        "crash-queued",
        "Queued behind recovered claim",
        "run after slot release",
        "shell",
        None,
    );
    assert_eq!(show_status(&show(&admin, &queued)), "queued");

    // Crash the Worker without allowing it to drain or reap the shim/Harness.
    crash(&mut worker_guard.0, "worker");
    assert!(group_alive(pid_group), "Harness survives Worker SIGKILL");
    assert!(process_alive(shim_pid), "shim survives Worker SIGKILL");
    assert!(shim_socket.exists(), "shim.sock survives Worker SIGKILL");

    // Replace only the Worker executable; the running shim executable is untouched.
    install_binary(&worker, &installation.worker);
    let mut restarted_worker = spawn_daemon(&installation.worker, &envs);
    poll(
        "crashed Worker to return online",
        Duration::from_secs(15),
        || online(&admin),
    );
    poll("recovered live control", Duration::from_secs(20), || {
        (show(&admin, &active)["task"]["controlAvailable"] == true).then_some(())
    });
    let recovered = show(&admin, &active)["task"].clone();
    assert_eq!(recovered["claimedWorkerId"], worker_id.as_str());
    assert_eq!(recovered["slotId"], "slot-1");
    assert!(recovered["claimReleasedAtMs"].is_null());
    assert_eq!(show_status(&show(&admin, &queued)), "queued");
    let local_after_worker_restart = local_record(&home, &active);
    assert_eq!(
        local_after_worker_restart["executionRef"],
        execution_ref.as_str()
    );
    assert_eq!(local_after_worker_restart["shimPid"], shim_pid);

    // Crash the Hub while the recovered Worker and shim are live. Produce output while the
    // Hub is absent, then restart it from the newly installed executable on the same port.
    crash(&mut hub_guard.0, "hub");
    std::fs::write(task_dir.join("release"), b"release").expect("release Harness");
    poll(
        "Harness output while Hub is down",
        Duration::from_secs(15),
        || {
            std::fs::read_to_string(task_dir.join("events.jsonl"))
                .is_ok_and(|events| events.contains("after recovery"))
                .then_some(())
        },
    );
    install_binary(&hub, &installation.hub);
    let mut restarted_hub = start_hub_on_port(&installation.hub, &home, port).await;
    poll(
        "Worker reconnected to upgraded Hub",
        Duration::from_secs(20),
        || online(&admin),
    );
    poll(
        "recovered Round to settle idle",
        Duration::from_secs(20),
        || (show_status(&show(&admin, &active)) == "idle").then_some(()),
    );
    poll(
        "recovered control available",
        Duration::from_secs(20),
        || (show(&admin, &active)["task"]["controlAvailable"] == true).then_some(()),
    );
    let settled = show(&admin, &active)["task"].clone();
    assert_eq!(settled["claimedWorkerId"], worker_id.as_str());
    assert_eq!(settled["slotId"], "slot-1");
    assert!(settled["claimReleasedAtMs"].is_null());
    // Settlement and Round Result travel in separate Worker reports.
    let wait_for_result = |number| {
        poll("recovered Round result", Duration::from_secs(20), || {
            let detail = round_detail(&admin, &active, number);
            detail["result"].as_str().map(str::to_owned)
        })
    };
    assert_eq!(wait_for_result(1), "round one result");
    assert_eq!(show_status(&show(&admin, &queued)), "queued");

    let appended = admin.run(&[
        "--json",
        "append",
        &active,
        "--message",
        "continue after both crashes",
        "--request-id",
        "after-both-crashes",
    ]);
    assert_eq!(appended["outcome"], "accepted", "append: {appended}");
    poll(
        "Round 2 through recovered control",
        Duration::from_secs(20),
        || {
            rounds_page(&admin, &active)["rounds"]
                .as_array()
                .is_some_and(|rounds| {
                    rounds
                        .iter()
                        .any(|round| round["number"] == 2 && round["endedAtMs"].is_number())
                })
                .then_some(())
        },
    );
    assert_eq!(wait_for_result(2), "round 2 result");
    let closed = admin.run(&["--json", "close", &active]);
    assert_eq!(closed["outcome"], "accepted", "close: {closed}");
    poll("active Task finished", Duration::from_secs(25), || {
        (show_status(&show(&admin, &active)) == "finished").then_some(())
    });
    poll(
        "shim and Harness group released",
        Duration::from_secs(15),
        || {
            if group_guard.0.is_some_and(group_alive) {
                return None;
            }
            // The kernel can reuse the PGID while we wait for the shim.
            group_guard.0 = None;
            (!shim_socket.exists()).then_some(())
        },
    );
    let queued_dir = home.join("worker/tasks").join(&queued);
    poll(
        "queued Task claimed after slot release",
        Duration::from_secs(25),
        || {
            (show_status(&show(&admin, &queued)) == "running"
                && std::fs::read_to_string(queued_dir.join("events.jsonl"))
                    .is_ok_and(|events| events.contains("before crash")))
            .then_some(())
        },
    );
    std::fs::write(queued_dir.join("release"), b"release").expect("release queued Harness");
    poll("queued Task to finish", Duration::from_secs(25), || {
        (show_status(&show(&admin, &queued)) == "finished").then_some(())
    });
    assert_eq!(
        show(&admin, &active)["task"]["claimedWorkerId"],
        worker_id.as_str()
    );
    assert_eq!(
        show(&admin, &queued)["task"]["claimedWorkerId"],
        worker_id.as_str()
    );

    shutdown(&mut restarted_worker.0, "worker");
    shutdown(&mut restarted_hub.0, "hub");
    let connection = Connection::open(home.join("hub/hub.sqlite")).expect("reopen Hub database");
    let active_claims: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM task_claims WHERE released_at_ms IS NULL",
            [],
            |row| row.get(0),
        )
        .expect("count active claims");
    let claims: i64 = connection
        .query_row("SELECT COUNT(*) FROM task_claims", [], |row| row.get(0))
        .expect("count retained claims");
    assert_eq!(active_claims, 0, "no stale claim may remain after recovery");
    assert_eq!(claims, 2, "each Task keeps exactly one claim row");
}
