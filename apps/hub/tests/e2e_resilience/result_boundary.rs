//! Result boundary: an unreadable local Result file never clears or replaces the copy the
//! Hub already holds (`harness-integration.md`).

use std::time::{Duration, Instant};

use crate::fixtures::{clear_trust_gates, create_task, show, status};
use crate::harness::{
    binaries, cli, enroll_and_pair, online_epoch, poll, record, run_worker, shutdown, spawn_daemon,
    start_hub,
};

/// A Process executor that writes one Result, waits for the Hub to hold it, then makes the
/// file unreadable (group-readable) and overwrites it before exiting.
///
/// The Worker reads the Result file `O_NOFOLLOW` and only accepts an owner-only mode, so the
/// second content is `Unreadable` and must leave the Hub copy untouched.
fn unreadable_result_yaml(hub_url: &str) -> String {
    let document = r#"hubUrl: 'HUB_URL'
slots:
  - slotId: boundary-slot
    capabilities: [{name: shell, state: available}]
    executors:
      - id: exec-boundary
        kind: process
        program: /bin/sh
        args:
          - -c
          - |
            umask 077
            task=""
            result=""
            while IFS= read -r line; do
              case "$line" in
                'Myrlet Task ID: '*) task="${line#Myrlet Task ID: }" ;;
                'Optionally write the final Markdown result '*) result="${line##* to }" ;;
              esac
            done
            printf '# First result\n' > "$result"
            # Wait until the Worker has relayed the first Result to the Hub.
            deadline=$(( $(date +%s) + 15 ))
            while [ "$(date +%s)" -lt "$deadline" ]; do
              if "$MYRLET_CLI" --json tasks show "$task" 2>/dev/null | grep -q 'First result'; then
                break
              fi
              sleep 0.2
            done
            printf '# Second result\n' > "$result"
            chmod 0644 "$result"
"#;
    document.replace("HUB_URL", hub_url)
}

#[tokio::test]
async fn an_unreadable_result_file_never_clears_the_hub_copy() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).expect("create home");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let cli = cli(&cli_bin, &home, &hub_url);
    let env_home = home.to_str().expect("utf-8 home");

    enroll_and_pair(&cli, &worker_bin, &home, &hub_url);
    std::fs::write(
        home.join("worker/worker.yaml"),
        unreadable_result_yaml(&hub_url),
    )
    .expect("write worker.yaml");
    run_worker(&worker_bin, &home, &["check-config"]);
    let mut worker_guard = spawn_daemon(
        &worker_bin,
        &[
            ("MYRLET_HOME", env_home),
            ("MYRLET_CLI", cli_bin.to_str().expect("cli path")),
        ],
    );
    poll("worker online", Duration::from_secs(10), || {
        online_epoch(&cli)
    });
    clear_trust_gates(&cli);

    let task = create_task(
        &cli,
        "result-boundary",
        "Unreadable result",
        "shell",
        "exec-boundary",
    );
    poll("the task to finish", Duration::from_secs(40), || {
        (status(&show(&cli, &task)) == "finished").then_some(())
    });

    // Result sync is independent of Finish, so watch a bounded window: the stored value
    // must never become the unreadable second write, and the readable first one survives.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let shown = show(&cli, &task);
        let stored = record(&shown).and_then(|task| task.get("resultMarkdown"));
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
