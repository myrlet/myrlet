//! Cross-process end-to-end scenarios driving the real `hub`, `worker`, and `myrlet`
//! binaries. The process helpers live in the shared harness and fixtures.

use std::path::Path;
use std::time::Duration;

use serde_json::json;

use crate::fixtures::{
    clear_trust_gates, show, show_status, status, submit_task, submit_task_preferring,
};
use crate::harness::{
    binaries, cli, enroll_and_pair, online, poll, record, register_capability, run_cli_once,
    shutdown, spawn_daemon, start_hub, write_script, SHARED_BOUNDARY,
};

/// Quote a path for a single-quoted shell word, escaping any embedded `'`.
fn shell_quote(path: &Path) -> String {
    path.display().to_string().replace('\'', r"'\''")
}

/// A Worker whose `process` Executor publishes Progress and writes a Result.
///
/// The startup prompt is one context command: the Executor reads the Task ID from it,
/// asks `myrlet context` for the Progress and Result paths, and saves the complete
/// Context so the test can assert on it.
///
/// Executor kinds are unique per Worker and the first is the default, so two Executors for
/// one Worker need distinct kinds; `pi` is the second, pointed at a local sleep script
/// because only `process` takes `args`.
fn worker_yaml(
    hub_url: &str,
    sleep_script: &Path,
    cli: &Path,
    home: &Path,
    context_path: &Path,
) -> String {
    let document = r#"hub: 'HUB_URL'
slots: 2
capabilities: [shell]
executors:
  - kind: process
    path: /bin/sh
    args:
      - -c
      - |
        task=""
        while IFS= read -r line; do
          case "$line" in
            'Run myrlet context '*) task="${line#Run myrlet context }"; task="${task%.}" ;;
          esac
        done
        umask 077
        context="$(MYRLET_HOME='HOME_PATH' 'CLI_PATH' context "$task")"
        printf '%s\n' "$context" > 'CONTEXT_PATH'
        progress="$(printf '%s\n' "$context" | sed -n 's/^Progress file: //p' | head -n 1)"
        result="$(printf '%s\n' "$context" | sed -n 's/^Result file: //p' | head -n 1)"
        printf '{"progress":[{"index":1,"title":"e2e progress ok","status":"done","estimateMin":1}]}' > "$progress"
        printf '# Findings\n' > "$result"
  - kind: pi
    path: GROUND_SLEEP
"#;
    document
        .replace("HUB_URL", hub_url)
        .replace("GROUND_SLEEP", &sleep_script.display().to_string())
        .replace("CLI_PATH", &shell_quote(cli))
        .replace("HOME_PATH", &shell_quote(home))
        .replace("CONTEXT_PATH", &shell_quote(context_path))
}

/// Write an executable helper script (`0700`).

#[tokio::test]
async fn cross_process_hub_worker_cli_end_to_end() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    protocol::ensure_private_dir(&home).expect("create home");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let cli = cli(&cli_bin, &home, &hub_url);
    register_capability(&cli, "shell");

    // 1./2. Enroll a worker, pair the real binary with its one-shot code, then 3./4.
    // write its config and validate it offline.
    enroll_and_pair(&cli, &worker_bin, &home, &hub_url);
    assert!(
        home.join("worker/credentials.json").exists(),
        "pair wrote no credentials"
    );
    let started = directory.path().join("sleep.started");
    let sleep_script = write_script(
        directory.path(),
        "sleep.sh",
        &format!(
            "#!/bin/sh\n: > '{}'\nprintf '%s\\n' '{{\"type\":\"agent_start\"}}'\nexec sleep 30\n",
            shell_quote(&started)
        ),
    );
    let context_path = directory.path().join("context.md");
    protocol::write_private_file_atomic(
        &home.join("worker/worker.yaml"),
        worker_yaml(&hub_url, &sleep_script, &cli_bin, &home, &context_path).as_bytes(),
    )
    .expect("write worker.yaml");
    run_cli_once(&cli_bin, &home, &["check", "config"]);

    // 5. Start the daemon and wait until the hub reports it online.
    let mut worker_guard = spawn_daemon(
        &worker_bin,
        &[("MYRLET_HOME", home.to_str().unwrap()), SHARED_BOUNDARY],
    );
    poll("the worker to come online", Duration::from_secs(10), || {
        let listed = cli.run(&["--json", "list", "workers"]);
        (listed["workers"][0]["online"] == serde_json::json!(true)).then_some(())
    });
    clear_trust_gates(&cli);

    // 6. Submit authorizes work; the Worker claims it after a wakeup and runs it.
    let first = submit_task(
        &cli,
        "e2e-1",
        "E2E progress",
        "Write progress",
        "shell",
        None,
    );
    let shown = poll(
        "the submitted task to finish and report Progress",
        Duration::from_secs(20),
        || {
            if show_status(&show(&cli, &first)) != "finished" {
                return None;
            }
            let detail = cli.run(&["--json", "show", &first, "--round", "1"]);
            let reported = detail["progress"][0]["title"] == json!("e2e progress ok")
                && detail["progress"][0]["status"] == json!("done");
            reported.then_some(detail)
        },
    );
    let record = shown.clone();
    assert_eq!(
        show_status(&show(&cli, &first)),
        "finished",
        "an auto Task closes on settlement"
    );
    let task = show(&cli, &first);
    assert_eq!(task["task"]["slotId"], "slot-1");
    // The Harness resolved every path through the one-call Context, whose four sections
    // are the complete claim-captured view.
    let context = std::fs::read_to_string(&context_path).expect("the Harness saved its Context");
    for heading in ["# Hub", "# Space", "# Worker", "# Task"] {
        assert!(
            context.lines().any(|line| line == heading),
            "the Context output must contain a `{heading}` heading:\n{context}"
        );
    }
    assert_eq!(
        record["progress"][0]["title"], "e2e progress ok",
        "the Round detail carries the ordered steps: {record}"
    );
    assert_eq!(record["progress"][0]["status"], "done");
    assert_eq!(record["number"], 1);
    assert_eq!(record["reason"], "closed");
    let summary = cli.run(&["--json", "list", "tasks"]);
    let listed = summary["tasks"]
        .as_array()
        .expect("task summaries")
        .iter()
        .find(|task| task["id"] == first.as_str())
        .expect("the finished task summary");
    assert!(
        listed.get("progress").is_none() && listed.get("progressSummary").is_none(),
        "a summary derives only the Round aggregate: {listed}"
    );
    assert_eq!(listed["rounds"]["observed"], 1);
    assert_eq!(listed["rounds"]["settled"], 1);
    assert_eq!(listed["rounds"]["completedSteps"], 1);
    assert_eq!(listed["rounds"]["knownSteps"], 1);

    // 7. Submit -> claim -> cancel while the Harness sleeps.
    let second = submit_task_preferring(&cli, "e2e-2", "E2E cancel", "shell", "pi");
    poll(
        "the second task's sleep script to start",
        Duration::from_secs(10),
        || started.exists().then_some(()),
    );
    // The Task is claimed and its Round is open before the cancel lands.
    poll("the second task to start", Duration::from_secs(10), || {
        let shown = show(&cli, &second);
        (show_status(&shown) == "running").then_some(shown)
    });
    let running = show(&cli, &second);
    assert_eq!(running["task"]["executorKind"], "pi");
    assert_eq!(running["task"]["rounds"]["current"], 1, "{running}");
    let cancel = ["--json", "cancel", &second, "--reason", "stop e2e"];
    let cancelled = cli.run(&cancel);
    assert_eq!(status(&cancelled), "cancelled", "cancel: {cancelled}");
    let shown = cli.run(&["--json", "show", &second]);
    assert_eq!(show_status(&shown), "cancelled", "show 2: {shown}");
    // Cancellation is terminal immediately but the live work still holds its claim until
    // the Worker confirms real termination and reports Finish.
    poll(
        "the cancelled execution's claim to release",
        Duration::from_secs(10),
        || {
            let task = &show(&cli, &second)["task"];
            (!crate::fixtures::is_claimed_status(task["status"].as_str().unwrap_or(""))
                && task["claimReleasedAtMs"].is_number())
            .then_some(())
        },
    );

    // Once the Hub has the result, reading it requires no connection to the producer.
    poll("Markdown result to sync", Duration::from_secs(10), || {
        (cli.run(&["--json", "show", &first])["task"]["deliverable"]["result"]["markdown"]
            == json!("# Findings\n"))
        .then_some(())
    });
    shutdown(&mut worker_guard.0, "worker");
    assert_eq!(
        cli.run(&["--json", "show", &first])["task"]["deliverable"]["result"]["markdown"],
        json!("# Findings\n")
    );
    shutdown(&mut hub_guard.0, "hub");
}

/// A Harness-style worker that writes a Result and calls `myrlet done` before exiting.
///
/// The local CLI talks to the Worker over `worker/control.sock` under `MYRLET_HOME`, so the
/// executor sets it rather than depending on the daemon's inherited environment.
fn done_yaml(hub_url: &str, cli: &Path, home: &Path) -> String {
    let document = r#"hub: 'HUB_URL'
slots: 1
capabilities: [shell]
executors:
  - kind: process
    path: /bin/sh
    args:
      - -c
      - |
        task=""
        while IFS= read -r line; do
          case "$line" in
            'Run myrlet context '*) task="${line#Run myrlet context }"; task="${task%.}" ;;
          esac
        done
        context="$(MYRLET_HOME=MYRLET_HOME_VALUE "$MYRLET_CLI" context "$task")"
        result="$(printf '%s\n' "$context" | sed -n 's/^Result file: //p' | head -n 1)"
        umask 077
        printf '# Harness result\n\n- done via CLI\n' > "$result"
        MYRLET_HOME=MYRLET_HOME_VALUE "$MYRLET_CLI" done "$task" > /dev/null 2>&1 || printf 'done command failed\n' >> "$result"
"#;
    let escaped_home = home.display().to_string().replace('\'', r"'\''");
    document
        .replace("HUB_URL", hub_url)
        .replace("MYRLET_HOME_VALUE", &format!("'{escaped_home}'"))
        .replace("$MYRLET_CLI", &cli.display().to_string())
}

#[tokio::test]
async fn a_harness_can_call_done_and_clear_its_result_after_finish() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    protocol::ensure_private_dir(&home).expect("create home");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let cli = cli(&cli_bin, &home, &hub_url);
    register_capability(&cli, "shell");
    enroll_and_pair(&cli, &worker_bin, &home, &hub_url);
    protocol::write_private_file_atomic(
        &home.join("worker/worker.yaml"),
        done_yaml(&hub_url, &cli_bin, &home).as_bytes(),
    )
    .expect("write worker.yaml");
    let mut worker_guard = spawn_daemon(
        &worker_bin,
        &[("MYRLET_HOME", home.to_str().unwrap()), SHARED_BOUNDARY],
    );
    poll("the worker to come online", Duration::from_secs(10), || {
        let listed = cli.run(&["--json", "list", "workers"]);
        (listed["workers"][0]["online"] == serde_json::json!(true)).then_some(())
    });
    clear_trust_gates(&cli);

    let task = submit_task(
        &cli,
        "done-1",
        "Done via CLI",
        "Write the result",
        "shell",
        None,
    );
    // `done` syncs the Result independently of Finish, so the Result can arrive while
    // the Task is still running; wait for the Worker-observed exit separately.
    poll(
        "the harness result to reach the Hub",
        Duration::from_secs(10),
        || {
            let shown = cli.run(&["--json", "show", &task]);
            (shown["task"]["deliverable"]["result"]["markdown"]
                == json!("# Harness result\n\n- done via CLI\n"))
            .then_some(())
        },
    );
    poll(
        "worker exit to finish the Task",
        Duration::from_secs(10),
        || {
            let shown = cli.run(&["--json", "show", &task]);
            (show_status(&shown) == "finished").then_some(())
        },
    );

    // The Harness deleted its file; a later sync after Finish clears the Hub copy.
    let result_path = home.join("worker/tasks").join(&task).join("result.md");
    assert!(result_path.exists(), "harness wrote its result file");
    std::fs::remove_file(&result_path).expect("delete result file");
    let cleared = cli.run(&["result", &task, "--json"]);
    assert!(
        cleared["hubConfirmed"].as_bool() == Some(true),
        "sync confirmed: {cleared}"
    );
    poll("the Hub result to clear", Duration::from_secs(10), || {
        (cli.run(&["--json", "show", &task])["task"]["deliverable"]["result"]["markdown"]
            == serde_json::Value::Null)
            .then_some(())
    });

    shutdown(&mut worker_guard.0, "worker");
    shutdown(&mut hub_guard.0, "hub");
}

/// A Harness explicitly registers a local Artifact and an external Link through the CLI.
///
/// The real `myrlet` binary calls the Worker control socket; the Worker stages the file,
/// uploads it, and the Hub exposes the confirmed Artifact and Link on Task detail.
#[tokio::test]
async fn harness_cli_registers_an_artifact_and_link() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    protocol::ensure_private_dir(&home).expect("create home");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let cli = cli(&cli_bin, &home, &hub_url);
    register_capability(&cli, "shell");
    enroll_and_pair(&cli, &worker_bin, &home, &hub_url);

    let script = format!(
        "#!/bin/sh\n\
         task=\"\"\n\
         while IFS= read -r line; do\n\
           case \"$line\" in\n\
             'Run myrlet context '*) task=\"${{line#Run myrlet context }}\"; task=\"${{task%.}}\" ;;\n\
           esac\n\
         done\n\
         umask 077\n\
         artifact=\"$(mktemp)\"\n\
         printf 'delivered artifact bytes\\n' > \"$artifact\"\n\
         '{cli}' --json attach \"$task\" \"$artifact\" >/dev/null\n\
         empty=\"$(mktemp)\"\n\
         '{cli}' --json attach \"$task\" \"$empty\" >/dev/null\n\
         '{cli}' --json link \"$task\" 'https://example.com/report' --title 'Hosted report' >/dev/null\n\
         rm -f \"$artifact\" \"$empty\"\n",
        cli = cli_bin.display()
    );
    let script_path = write_script(directory.path(), "deliver.sh", &script);
    let worker_yaml = format!(
        "hub: '{hub_url}'\nslots: 1\ncapabilities: [shell]\nexecutors:\n  - kind: process\n    path: '{}'\n",
        script_path.display()
    );
    protocol::write_private_file_atomic(&home.join("worker/worker.yaml"), worker_yaml.as_bytes())
        .expect("write worker.yaml");
    run_cli_once(&cli_bin, &home, &["check", "config"]);

    let mut worker_guard = spawn_daemon(
        &worker_bin,
        &[("MYRLET_HOME", home.to_str().unwrap()), SHARED_BOUNDARY],
    );
    poll("the worker to come online", Duration::from_secs(10), || {
        let listed = cli.run(&["--json", "list", "workers"]);
        (listed["workers"][0]["online"] == serde_json::json!(true)).then_some(())
    });
    clear_trust_gates(&cli);

    let task = submit_task(
        &cli,
        "e2e-deliverable",
        "Deliverables",
        "Publish outputs",
        "shell",
        None,
    );
    let shown = poll("the deliverable to settle", Duration::from_secs(15), || {
        let shown = cli.run(&["--json", "show", &task]);
        let deliverable = &shown["task"]["deliverable"];
        (show_status(&shown) == "finished"
            && deliverable["artifacts"]
                .as_array()
                .is_some_and(|items| items.len() == 2)
            && deliverable["links"]
                .as_array()
                .is_some_and(|items| items.len() == 1))
        .then_some(shown)
    });
    let deliverable = &shown["task"]["deliverable"];
    let artifacts = deliverable["artifacts"]
        .as_array()
        .expect("artifact metadata");
    assert!(artifacts.iter().all(|artifact| artifact["name"]
        .as_str()
        .is_some_and(|name| name.starts_with("tmp."))));
    let empty = artifacts
        .iter()
        .find(|artifact| artifact["sizeBytes"] == 0)
        .expect("an empty Artifact");
    assert_eq!(empty["sha256"], protocol::sha256_hex(b""));
    assert_eq!(
        artifacts
            .iter()
            .find(|artifact| artifact["sizeBytes"] != 0)
            .expect("a non-empty Artifact")["sizeBytes"],
        b"delivered artifact bytes\n".len()
    );
    assert_eq!(deliverable["links"][0]["url"], "https://example.com/report");
    assert_eq!(deliverable["links"][0]["title"], "Hosted report");
    assert_eq!(deliverable["result"], serde_json::Value::Null);

    shutdown(&mut worker_guard.0, "worker");
    shutdown(&mut hub_guard.0, "hub");
}

/// A spawn failure before Round 1 marks the Task terminal `failed` with its readable
/// diagnostic and keeps a `depends_on: finished` dependent `held`.
#[tokio::test]
async fn a_missing_executor_marks_the_task_failed_and_keeps_dependents_held() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    protocol::ensure_private_dir(&home).expect("create home");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let cli = cli(&cli_bin, &home, &hub_url);
    let env_home = home.to_str().expect("utf-8 home");
    register_capability(&cli, "shell");

    enroll_and_pair(&cli, &worker_bin, &home, &hub_url);
    let missing = home.join("no-such-executor");
    let yaml = format!(
        "hub: '{hub_url}'\nslots: 1\ncapabilities: [shell]\nexecutors:\n  - kind: process\n    path: '{}'\n",
        missing.display()
    );
    protocol::write_private_file_atomic(&home.join("worker/worker.yaml"), yaml.as_bytes())
        .expect("write worker.yaml");

    let prereq = submit_task(
        &cli,
        "missing-executor",
        "Missing executor",
        "resilience",
        "shell",
        None,
    );
    let dependent_json = cli.run(&[
        "--json",
        "submit",
        "--idempotency-key",
        "missing-executor-dependent",
        "--title",
        "Dependent",
        "--prompt",
        "resilience",
        "--capability",
        "shell",
        "--depends-on",
        &prereq,
    ]);
    assert_eq!(status(&dependent_json), "held");
    let dependent = dependent_json["id"].as_str().expect("id").to_owned();

    let mut worker_guard = spawn_daemon(&worker_bin, &[("MYRLET_HOME", env_home), SHARED_BOUNDARY]);
    poll("worker online", Duration::from_secs(10), || online(&cli));
    clear_trust_gates(&cli);

    let failed = poll(
        "the spawn-failed Task to enter failed",
        Duration::from_secs(15),
        || {
            let shown = show(&cli, &prereq);
            (show_status(&shown) == "failed").then_some(shown)
        },
    );
    let task = record(&failed).expect("Task record");
    assert!(task["finishedAtMs"].is_null(), "{task}");
    assert!(task["terminalAtMs"].is_number(), "{task}");
    assert_eq!(task["rounds"]["observed"], 0, "{task}");
    let diagnostic = task["failureDiagnostic"]
        .as_str()
        .expect("the spawn failure retains a readable diagnostic");
    assert!(
        diagnostic.contains("no-such-executor") || diagnostic.contains("spawn"),
        "diagnostic: {diagnostic}"
    );

    let held = show(&cli, &dependent);
    assert_eq!(show_status(&held), "held", "{held}");
    let blocked = record(&held).expect("Task record")["blockedBy"]
        .as_array()
        .expect("blockedBy");
    assert_eq!(blocked[0]["taskId"], prereq.as_str());
    assert_eq!(blocked[0]["status"], "failed");
    let eligibility = cli.run(&["--json", "eligibility", &dependent]);
    assert_eq!(eligibility["claimable"], false, "{eligibility}");

    shutdown(&mut worker_guard.0, "worker");
    shutdown(&mut hub_guard.0, "hub");
}
