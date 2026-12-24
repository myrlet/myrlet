//! Cross-process Worker restart with a live per-Task shim: SIGTERM the Worker, keep the
//! Harness alive, and verify the next Worker reconnects `shim.sock`, restores live control,
//! and catches up output produced while no Worker ran.

use std::path::Path;
use std::time::Duration;

use crate::fixtures::{clear_trust_gates, round_detail, rounds_page, show, show_status};
use crate::harness::{
    binaries, cli, enroll_and_pair, online, poll, shutdown, spawn_daemon, start_hub_retrying,
    write_script, SHARED_BOUNDARY,
};

/// The controlled interactive Claude Stream JSON fake. It emits its open-Round output, waits
/// for the test's release file while the Worker is down, then completes the turn and serves
/// later stdin messages.
const HARNESS: &str = r#"#!/bin/sh
umask 077
IFS= read -r line
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"before restart"}]}}\n'
while [ ! -f release ]; do sleep 0.05; done
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"after restart"}]}}\n'
printf '# E2E recovery result\n' > result.md
mkdir -p rounds/1
printf '{"progress":[{"index":1,"title":"recovered step","status":"done","estimateMin":1}]}\n' > rounds/1/progress.json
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

fn group_alive(pgid: i32) -> bool {
    // SAFETY: signal 0 only probes process-group existence.
    let result = unsafe { libc::kill(-pgid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

struct GroupGuard(i32);
impl Drop for GroupGuard {
    fn drop(&mut self) {
        if group_alive(self.0) {
            // SAFETY: negative pid targets the isolated Harness process group this test created.
            unsafe { libc::kill(-self.0, libc::SIGKILL) };
        }
    }
}

fn workspace_events(task_dir: &Path) -> String {
    std::fs::read_to_string(task_dir.join("events.jsonl")).unwrap_or_default()
}

#[tokio::test]
async fn worker_sigterm_preserves_shim_and_new_worker_reconnects_live_control() {
    let (hub, worker, myrlet) = binaries();
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    protocol::ensure_private_dir(&home).unwrap();
    let (mut server, port) = start_hub_retrying(&hub, &home).await;
    let url = crate::harness::hub_url(port);
    let admin = cli(&myrlet, &home, &url);
    enroll_and_pair(&admin, &worker, &home, &url);
    let fixture = write_script(dir.path(), "shim-harness.sh", HARNESS);
    let config = format!(
        "hub: '{url}'\nshutdownTimeoutMs: 5000\nslots: 1\nexecutors:\n  - kind: claude\n    path: '{}'\n",
        fixture.display()
    );
    protocol::write_private_file_atomic(&home.join("worker/worker.yaml"), config.as_bytes())
        .unwrap();
    let envs = [("MYRLET_HOME", home.to_str().unwrap()), SHARED_BOUNDARY];
    let mut worker_guard = spawn_daemon(&worker, &envs);
    poll("worker online", Duration::from_secs(10), || online(&admin));
    clear_trust_gates(&admin);

    let created = admin.run(&[
        "--json",
        "submit",
        "--idempotency-key",
        "shim-restart",
        "--title",
        "Shim restart",
        "--prompt",
        "Recover across Worker restart",
        "--completion-policy",
        "manual",
    ]);
    let id = created["id"].as_str().expect("task id").to_owned();
    let task_dir = home.join("worker/tasks").join(&id);
    poll(
        "Round 1 open with Harness output",
        Duration::from_secs(20),
        || {
            (show_status(&show(&admin, &id)) == "running"
                && workspace_events(&task_dir).contains("before restart"))
            .then_some(())
        },
    );
    let local: serde_json::Value =
        serde_json::from_slice(&std::fs::read(task_dir.join("task.json")).unwrap()).unwrap();
    let execution_ref = local["executionRef"].as_str().expect("executionRef");
    let pgid: i32 = execution_ref
        .split(':')
        .nth(2)
        .and_then(|value| value.parse().ok())
        .expect("pgid in executionRef");
    let shim_socket = task_dir.join("shim.sock");
    assert!(shim_socket.exists(), "the live execution exposes shim.sock");
    let _guard = GroupGuard(pgid);
    assert!(group_alive(pgid), "the Harness process group is alive");

    // SIGTERM the Worker process. It must exit cleanly without signalling the shim/Harness.
    shutdown(&mut worker_guard.0, "worker");
    assert!(group_alive(pgid), "the Harness survives Worker SIGTERM");
    assert!(
        shim_socket.exists(),
        "the shim socket survives Worker SIGTERM"
    );

    // While no Worker process exists, the Harness completes its turn and writes its outputs.
    std::fs::write(task_dir.join("release"), b"release").unwrap();
    poll(
        "Harness completion written while Worker is down",
        Duration::from_secs(15),
        || {
            let events = workspace_events(&task_dir);
            (events.contains("after restart") && events.contains("round one result")).then_some(())
        },
    );

    // Start a new Worker process on the same home; it reconnects shim.sock.
    let mut restarted = spawn_daemon(&worker, &envs);
    poll("restarted worker online", Duration::from_secs(15), || {
        online(&admin)
    });
    poll(
        "recovered manual Task idle",
        Duration::from_secs(20),
        || (show_status(&show(&admin, &id)) == "idle").then_some(()),
    );
    poll("reported live control", Duration::from_secs(20), || {
        (show(&admin, &id)["task"]["controlAvailable"] == true).then_some(())
    });
    poll("caught-up Result", Duration::from_secs(15), || {
        (show(&admin, &id)["task"]["deliverable"]["result"]["markdown"]
            == "# E2E recovery result\n")
            .then_some(())
    });
    poll(
        "caught-up Progress and Round Result",
        Duration::from_secs(15),
        || {
            let detail = round_detail(&admin, &id, 1);
            (detail["progress"][0]["title"] == "recovered step"
                && detail["result"] == "round one result")
                .then_some(())
        },
    );
    let activity = admin.run(&["--json", "activity", &id]);
    assert!(
        activity.to_string().contains("after restart"),
        "the disconnect-window Activity was uploaded: {activity}"
    );

    // Live Append reaches the surviving Harness and opens Round 2.
    let append = admin.run(&[
        "--json",
        "append",
        &id,
        "--message",
        "continue after restart",
        "--request-id",
        "after-restart",
    ]);
    assert_eq!(
        append["outcome"], "accepted",
        "append after restart: {append}"
    );
    poll(
        "Round 2 settled through recovered control",
        Duration::from_secs(20),
        || {
            (rounds_page(&admin, &id)["rounds"]
                .as_array()
                .is_some_and(|rounds| {
                    rounds.len() >= 2 && rounds.iter().all(|round| round["endedAtMs"].is_number())
                }))
            .then_some(())
        },
    );
    let second = round_detail(&admin, &id, 2);
    assert_eq!(
        second["result"], "round 2 result",
        "Round 2 result: {second}"
    );

    // Explicit Close drains through the recovered native stdin and finishes the Task.
    let close = admin.run(&["--json", "close", &id]);
    assert_eq!(close["outcome"], "accepted", "close: {close}");
    poll("Task finished after close", Duration::from_secs(25), || {
        (show_status(&show(&admin, &id)) == "finished").then_some(())
    });
    poll("Harness group released", Duration::from_secs(15), || {
        (!group_alive(pgid)).then_some(())
    });

    shutdown(&mut restarted.0, "worker");
    shutdown(&mut server.0, "hub");
}
