//! Task, Worker, and `worker.yaml` fixtures shared by the cross-process scenarios.
//!
//! Capabilities are Worker-level and Admin-registered, and Executor kinds are
//! `claude | codex | pi | process` with no per-Executor id. Fixtures therefore choose a
//! configured kind (never an old `exec-*` id) and the caller registers every capability a
//! Task requires before submitting it.

use std::path::Path;

use crate::harness::{worker_json, Cli};

/// The status of a Task record returned by `submit` or `cancel`.
pub(crate) fn status(value: &serde_json::Value) -> &str {
    value["status"].as_str().unwrap_or("")
}

/// The status inside a `show` response, which wraps the record under `task`.
pub(crate) fn show_status(value: &serde_json::Value) -> &str {
    value["task"]["status"].as_str().unwrap_or("")
}

/// The statuses that hold the Task's claim (`TaskStatus::is_claimed`): a claimed Slot is
/// never free for another Task until confirmed Finish.
pub(crate) fn is_claimed_status(status: &str) -> bool {
    matches!(status, "starting" | "running" | "idle" | "closing")
}

/// Whether a Task read reports the claim as still held.
pub(crate) fn claimed(cli: &Cli<'_>, id: &str) -> bool {
    is_claimed_status(show_status(&show(cli, id)))
}

/// One Round page from `myrlet rounds TASK`.
pub(crate) fn rounds_page(cli: &Cli<'_>, id: &str) -> serde_json::Value {
    cli.run(&["--json", "rounds", id])
}

/// The single Round detail (`show TASK --round N`), flattened summary plus Progress and
/// the Round Result.
pub(crate) fn round_detail(cli: &Cli<'_>, id: &str, number: u32) -> serde_json::Value {
    cli.run(&["--json", "show", id, "--round", &number.to_string()])
}

/// Submit one authorized Task requiring the registered `gpu` capability and return its id.
pub(crate) fn create_task(cli: &Cli<'_>, key: &str, title: &str, capability: &str) -> String {
    submit_task(cli, key, title, "resilience", capability, None)
}

pub(crate) fn show(cli: &Cli<'_>, id: &str) -> serde_json::Value {
    cli.run(&["--json", "show", id])
}

/// The Task record once it has finished, else `None`.
pub(crate) fn finished(cli: &Cli<'_>, id: &str) -> Option<()> {
    (show_status(&show(cli, id)) == "finished").then_some(())
}

/// The Task record once it has finished with the expected Result stored.
///
/// Result sync is independent of Finish and the Worker reconciles Finish first, so a Task
/// turns `finished` before its Result reaches the Hub. Polling only on `finished` would
/// race that write; wait for both facts before asserting on the Result.
pub(crate) fn finished_with_result(cli: &Cli<'_>, id: &str, expected: &str) -> Option<()> {
    let shown = show(cli, id);
    let complete = show_status(&shown) == "finished"
        && crate::harness::record(&shown).and_then(|task| {
            task.get("deliverable")
                .and_then(|d| d.get("result"))
                .and_then(|r| r.get("markdown"))
        }) == Some(&serde_json::Value::String(expected.to_owned()));
    complete.then_some(())
}

/// The Task once it has finished with the expected Progress relayed for Round 1.
///
/// Finish and Progress are reconciled independently (Finish first, then Activity, Progress,
/// and Result), so `finished` alone does not prove Progress arrived. Progress lives on the
/// Round now, so the ordered steps are read from the Round detail; the derived `rounds`
/// aggregate is read from the Task summary.
pub(crate) fn finished_with_progress(
    cli: &Cli<'_>,
    id: &str,
    expected_title: &str,
) -> Option<serde_json::Value> {
    let shown = show(cli, id);
    if show_status(&shown) != "finished" {
        return None;
    }
    let summary = summary_of(cli, id)?;
    let detail = round_detail(cli, id, 1);
    let title = detail["progress"]
        .as_array()?
        .first()?
        .get("title")?
        .as_str()?;
    (title == expected_title).then_some(summary)
}

/// The `list tasks` summary for one Task, when the page carries it.
pub(crate) fn summary_of(cli: &Cli<'_>, id: &str) -> Option<serde_json::Value> {
    let page = cli.run(&["--json", "list", "tasks"]);
    page["tasks"]
        .as_array()?
        .iter()
        .find(|task| task["id"] == id)
        .cloned()
}

/// Submit one authorized Task with an explicit execution timeout.
pub(crate) fn create_task_with_timeout(
    cli: &Cli<'_>,
    key: &str,
    title: &str,
    timeout_seconds: u64,
) -> String {
    submit_task(
        cli,
        key,
        title,
        "long duration",
        "shell",
        Some(timeout_seconds),
    )
}

pub(crate) fn submit_task(
    cli: &Cli<'_>,
    key: &str,
    title: &str,
    prompt: &str,
    capability: &str,
    timeout_seconds: Option<u64>,
) -> String {
    let timeout = timeout_seconds.map(|seconds| seconds.to_string());
    let mut args = vec![
        "--json",
        "submit",
        "--idempotency-key",
        key,
        "--title",
        title,
        "--prompt",
        prompt,
        "--capability",
        capability,
    ];
    if let Some(timeout) = timeout.as_deref() {
        args.extend(["--timeout-seconds", timeout]);
    }
    created_id(cli, key, &args)
}

/// Submit one authorized Task soft-preferring `kind`, and return its id.
pub(crate) fn submit_task_preferring(
    cli: &Cli<'_>,
    key: &str,
    title: &str,
    capability: &str,
    kind: &str,
) -> String {
    created_id(
        cli,
        key,
        &[
            "--json",
            "submit",
            "--idempotency-key",
            key,
            "--title",
            title,
            "--prompt",
            "resilience",
            "--capability",
            capability,
            "--preferred-executor-kind",
            kind,
        ],
    )
}

fn created_id(cli: &Cli<'_>, key: &str, args: &[&str]) -> String {
    let created = cli.run(args);
    assert_eq!(status(&created), "queued", "submit {key}: {created}");
    created["id"].as_str().expect("id").to_owned()
}

pub(crate) fn clear_trust_gates(cli: &Cli<'_>) {
    let worker_id = worker_json(cli)["workerId"]
        .as_str()
        .expect("worker id")
        .to_owned();
    cli.run(&["--json", "approve", &format!("worker:{worker_id}")]);
}

pub(crate) fn line_count(path: &Path) -> usize {
    std::fs::read_to_string(path).map_or(0, |text| text.lines().count())
}

/// Quote a path for a single-quoted shell word, escaping any embedded `'`.
pub(crate) fn shell_quote(path: &Path) -> String {
    path.display().to_string().replace('\'', r"'\''")
}

/// A Worker with no capabilities, one Slot, and one Executor.
///
/// Capabilities are Worker-level now, so a Worker that reports none can only claim Tasks
/// that require none.
pub(crate) fn bare_yaml(hub_url: &str) -> String {
    format!("hub: '{hub_url}'\nslots: 1\nexecutors:\n  - kind: process\n    path: /bin/sh\n    args: ['-c', 'true']\n")
}

/// One single-Slot Worker whose `process` Executor runs `script` for a Task requiring
/// `capability`.
pub(crate) fn process_script_yaml(hub_url: &str, capability: &str, script: &Path) -> String {
    format!(
        "hub: '{hub_url}'\nslots: 1\ncapabilities: [{capability}]\nexecutors:\n  - kind: process\n    path: '{}'\n",
        script.display()
    )
}

/// Write `worker.yaml` owner-only, the mode the Worker's path vetting requires.
pub(crate) fn write_worker_yaml(home: &Path, yaml: &str) {
    protocol::write_private_file_atomic(&home.join("worker/worker.yaml"), yaml.as_bytes())
        .expect("write worker.yaml");
}

/// A Worker reporting `gpu` (registered first) whose one Executor writes one Progress step.
///
/// The startup prompt carries no paths any more: the Executor reads the Task ID from the
/// bootstrap line, asks `myrlet context` for the rest, and writes Progress where the Context
/// names it.
pub(crate) fn gpu_yaml(hub_url: &str, cli: &Path, home: &Path) -> String {
    let document = r#"hub: 'HUB_URL'
slots: 1
capabilities: [gpu]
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
        context="$(MYRLET_HOME='HOME_PATH' 'CLI_PATH' context "$task")"
        progress="$(printf '%s\n' "$context" | sed -n 's/^Progress file: //p' | head -n 1)"
        umask 077
        printf '{"progress":[{"index":1,"title":"gpu queued ok","status":"done","estimateMin":1}]}' > "$progress"
"#;
    document
        .replace("HUB_URL", hub_url)
        .replace("CLI_PATH", &shell_quote(cli))
        .replace("HOME_PATH", &shell_quote(home))
}

/// A two-Slot Worker whose `process` Executor counts runs and whose second Executor kind
/// (`pi`, pointed at a local sleep script) stays alive for the outage.
pub(crate) fn resync_yaml(hub_url: &str, counter: &Path, sleep_script: &Path) -> String {
    let document = r#"hub: 'HUB_URL'
slots: 2
capabilities: [shell]
executors:
  - {kind: process, path: /bin/sh, args: ['-c', 'echo run >> COUNTER']}
  - {kind: pi, path: SLEEP_SCRIPT}
"#;
    document
        .replace("HUB_URL", hub_url)
        .replace("COUNTER", &counter.display().to_string())
        .replace("SLEEP_SCRIPT", &sleep_script.display().to_string())
}

/// A Worker reporting `gpu` and preferring the non-default `pi` Executor for its Tasks.
///
/// Only `process` takes `args`, so `pi` is a Harness CLI kind pointed at a local sleep
/// script; the distinct kind is what a Task can soft-prefer, and the sleep keeps a
/// `cancelled` Task running when the cancel arrives.
pub(crate) fn gpu_two_executor_yaml(hub_url: &str, sleep_script: &Path) -> String {
    let document = r#"hub: 'HUB_URL'
slots: 1
capabilities: [gpu]
executors:
  - kind: process
    path: /bin/sh
    args: ['-c', 'true']
  - kind: pi
    path: SLEEP_SCRIPT
"#;
    document
        .replace("HUB_URL", hub_url)
        .replace("SLEEP_SCRIPT", &sleep_script.display().to_string())
}

pub(crate) fn silent_long_yaml(
    hub_url: &str,
    launches: &Path,
    cli: &Path,
    home: &Path,
    wait: &str,
) -> String {
    let document = r#"hub: 'HUB_URL'
slots: 1
capabilities: [shell]
executors:
  - kind: process
    path: /bin/sh
    args:
      - -c
      - |
        echo launch >> LAUNCH_COUNTER
        task=""
        while IFS= read -r line; do
          case "$line" in
            'Run myrlet context '*) task="${line#Run myrlet context }"; task="${task%.}" ;;
          esac
        done
        context="$(MYRLET_HOME='HOME_PATH' 'CLI_PATH' context "$task")"
        result="$(printf '%s\n' "$context" | sed -n 's/^Result file: //p' | head -n 1)"
        WAIT_FOR_EXIT
        umask 077
        printf '# Long task result\n\nNo progress was ever written.\n' > "$result"
"#;
    document
        .replace("HUB_URL", hub_url)
        .replace("WAIT_FOR_EXIT", wait)
        .replace("LAUNCH_COUNTER", &shell_quote(launches))
        .replace("CLI_PATH", &shell_quote(cli))
        .replace("HOME_PATH", &shell_quote(home))
}
