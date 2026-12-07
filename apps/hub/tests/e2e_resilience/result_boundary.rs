//! Result boundary: a local Result file that becomes unreadable never replaces or clears the
//! copy the Hub already holds (`harness-integration.md`).

use std::time::{Duration, Instant};

use crate::fixtures::{clear_trust_gates, create_task, show, show_status};
use crate::harness::{
    binaries, cli, enroll_and_pair, online, poll, record, register_capability, run_worker,
    shutdown, spawn_daemon, start_hub, write_script, SHARED_BOUNDARY,
};

/// A Process executor that writes one Result, waits for the Hub to hold it, then atomically
/// replaces the file with a group-readable copy before exiting.
///
/// The Worker opens the Result file `O_NOFOLLOW` and accepts only an owner-only mode, so the
/// second content reads as `Unreadable` and must leave the Hub copy untouched. Preparing the
/// replacement as a sibling and renaming it over the live file matters: writing over the live
/// file first and chmod-ing it afterwards leaves a window where the private file holds the
/// second text, and a Worker read in that window would legitimately relay it.
const BOUNDARY_SCRIPT: &str = r#"#!/bin/sh
umask 077
task=""
while IFS= read -r line; do
  case "$line" in
    'You are executing Myrlet Task '*) task="${line#You are executing Myrlet Task }"; task="${task%.}" ;;
  esac
done
context="$("$MYRLET_CLI" context "$task")"
result="$(printf '%s\n' "$context" | sed -n 's/^Result file: //p' | head -n 1)"
printf '# First result\n' > "$result"
# Wait until the Worker has relayed the first Result to the Hub.
deadline=$(( $(date +%s) + 15 ))
while [ "$(date +%s)" -lt "$deadline" ]; do
  if "$MYRLET_CLI" --json show "$task" 2>/dev/null | grep -q 'First result'; then
    break
  fi
  sleep 0.2
done
# Prepare the unreadable replacement beside the live file, then swap it in atomically.
printf '# Second result\n' > "$result.next"
chmod 0644 "$result.next"
mv "$result.next" "$result"
"#;

fn boundary_yaml(hub_url: &str, script: &std::path::Path) -> String {
    format!(
        "hub: '{hub_url}'\n\
slots: 1\n\
capabilities: [shell]\n\
executors:\n  - kind: process\n    path: {script}\n",
        script = script.display()
    )
}

#[tokio::test]
async fn an_unreadable_result_file_never_clears_the_hub_copy() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).expect("create home");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let client = cli(&cli_bin, &home, &hub_url);
    let env_home = home.as_path().to_str().expect("utf-8 home");
    let script = write_script(
        &directory.path().join("bin"),
        "boundary.sh",
        BOUNDARY_SCRIPT,
    );

    enroll_and_pair(&client, &worker_bin, &home, &hub_url);
    let yaml = boundary_yaml(&hub_url, &script);
    myrlet_protocol::write_private_file_atomic(&home.join("worker/worker.yaml"), yaml.as_bytes())
        .expect("write worker.yaml");
    run_worker(&worker_bin, &home, &["check-config"]);
    let cli_path = cli_bin.to_str().expect("cli path").to_owned();
    let mut worker_guard = spawn_daemon(
        &worker_bin,
        &[
            ("MYRLET_HOME", env_home),
            ("MYRLET_CLI", cli_path.as_str()),
            SHARED_BOUNDARY,
        ],
    );
    poll("worker online", Duration::from_secs(10), || online(&client));
    clear_trust_gates(&client);
    register_capability(&client, "shell");

    let task = create_task(&client, "result-boundary", "Unreadable result", "shell");
    poll("the task to finish", Duration::from_secs(40), || {
        (show_status(&show(&client, &task)) == "finished").then_some(())
    });

    // Result sync is independent of Finish, so watch a bounded window: the Hub copy must
    // never become the unreadable second write, and the readable first one must survive.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let shown = show(&client, &task);
        let stored = record(&shown).and_then(|task| {
            task.get("deliverable")
                .and_then(|d| d.get("result"))
                .and_then(|r| r.get("markdown"))
        });
        assert_ne!(
            stored,
            Some(&serde_json::Value::String("# Second result\n".to_owned())),
            "an unreadable file must never replace the Hub copy: {shown}"
        );
        if Instant::now() >= deadline {
            assert_eq!(
                stored,
                Some(&serde_json::Value::String("# First result\n".to_owned())),
                "the readable Result survives: {shown}"
            );
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    shutdown(&mut worker_guard.0, "worker");
    shutdown(&mut hub_guard.0, "hub");
}
