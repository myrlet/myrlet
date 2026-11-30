//! Cross-process end-to-end test driving the real `hub`, `worker`, and `myrlet` binaries.

use std::path::{Path, PathBuf};

use serde_json::json;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const ADMIN_TOKEN: &str = "e2e-secret";

/// RAII wrapper so a panicking test never leaks a daemon process.
struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn binaries() -> (PathBuf, PathBuf, PathBuf) {
    let hub_bin = PathBuf::from(env!("CARGO_BIN_EXE_hub"));
    let bin_dir = hub_bin.parent().expect("bin dir");
    let worker_bin = bin_dir.join(format!("worker{}", std::env::consts::EXE_SUFFIX));
    let cli_bin = bin_dir.join(format!("myrlet{}", std::env::consts::EXE_SUFFIX));
    for binary in [&worker_bin, &cli_bin] {
        assert!(
            binary.exists(),
            "missing {}: run cargo build --workspace --bins first",
            binary.display()
        );
    }
    (hub_bin, worker_bin, cli_bin)
}

/// Bind an ephemeral localhost port, then release it for the hub to claim.
fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().expect("local addr").port()
}

/// Read `key` from a CLI document, falling back to the Task record nested under `task`.
///
/// A `tasks show` response is `{ task, summary, related }`; the Task record itself also
/// nests its immutable definition under `task`.
fn field<'a>(value: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
    value
        .get(key)
        .or_else(|| value.get("task")?.get(key))
        .or_else(|| value.get("task")?.get("task")?.get(key))
}

fn status(value: &serde_json::Value) -> &str {
    field(value, "status")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("<missing>")
}

/// A `myrlet` CLI bound to one home directory and hub URL.
struct Cli<'a> {
    bin: &'a Path,
    home: &'a Path,
    hub_url: &'a str,
}

impl Cli<'_> {
    /// Run a subcommand, asserting a clean exit, and parse its stdout JSON.
    fn run(&self, args: &[&str]) -> serde_json::Value {
        let output = Command::new(self.bin)
            .args(args)
            .env("MYRLET_HOME", self.home)
            .env("MYRLET_HUB_URL", self.hub_url)
            .env("MYRLET_ADMIN_TOKEN", ADMIN_TOKEN)
            .stdin(Stdio::null())
            .output()
            .expect("run myrlet cli");
        assert!(
            output.status.success(),
            "myrlet {args:?} exited with {}\nstdout: {}\nstderr: {}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).expect("cli stdout is json")
    }

    /// Submit a Task requiring the registered `shell` capability and assert it is
    /// authorized (`queued`).
    fn submit(&self, key: &str, title: &str, prompt: &str) -> String {
        let submitted = self.run(&[
            "--json",
            "tasks",
            "submit",
            "--idempotency-key",
            key,
            "--title",
            title,
            "--prompt",
            prompt,
            "--capability",
            "shell",
            "--preferred-executor-kind",
            "process",
        ]);
        assert_eq!(status(&submitted), "queued", "submit {key}: {submitted}");
        field(&submitted, "id")
            .and_then(serde_json::Value::as_str)
            .expect("task id")
            .to_owned()
    }

    /// Register one capability in the Hub's Admin-managed list.
    fn register_capability(&self, name: &str) {
        let added = self.run(&[
            "--json",
            "capabilities",
            "add",
            name,
            "--description",
            "cross-process e2e fixture",
        ]);
        assert_eq!(added["capability"]["name"], name, "capability: {added}");
    }
}

/// Run a foreground `worker` subcommand, asserting a clean exit.
fn run_worker(worker_bin: &Path, home: &Path, args: &[&str]) {
    let output = Command::new(worker_bin)
        .args(args)
        .env("MYRLET_HOME", home)
        .stdout(Stdio::null())
        .output()
        .expect("run worker");
    assert!(
        output.status.success(),
        "worker {args:?} exited with {}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Retry `probe` for up to 10s, panicking with `what` when it never succeeds.
fn poll<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Some(value) = probe() {
            return value;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    panic!("timed out waiting for {what}");
}

/// Send `SIGTERM` to a daemon and require a clean exit within 5s.
fn shutdown(child: &mut Child, name: &str) {
    let pid = child.id().to_string();
    let killed = Command::new("/bin/kill")
        .arg("-TERM")
        .arg(&pid)
        .status()
        .expect("run /bin/kill");
    assert!(killed.success(), "kill -TERM {pid} failed");
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Some(exit) = child.try_wait().expect("try_wait") {
            assert!(exit.success(), "{name} exited uncleanly: {exit}");
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("{name} did not exit within 5s");
}

/// A Worker whose `process` Executor relays optional Progress and writes a Result.
///
/// Executor kinds are unique per Worker and the first is the default, so two Executors for
/// one Worker need distinct kinds; `pi` is the second, pointed at a local sleep script
/// because only `process` takes `args`.
fn worker_yaml(hub_url: &str, sleep_script: &Path) -> String {
    let document = r#"hub: 'HUB_URL'
slots: 2
capabilities: [shell]
executors:
  - kind: process
    path: /bin/sh
    args:
      - -c
      - |
        umask 077
        progress=""
        result=""
        while IFS= read -r line; do
          case "$line" in
            'Progress file: '*) progress="${line#Progress file: }" ;;
            'Optionally write the final Markdown result '*) result="$(printf '%s\n' "${line##* to }" | sed 's/,.*//')" ;;
          esac
        done
        printf '{"progress":[{"index":1,"title":"e2e progress ok","status":"done"}]}' > "$progress"
        printf '# Findings\n' > "$result"
  - kind: pi
    path: GROUND_SLEEP
"#;
    document
        .replace("HUB_URL", hub_url)
        .replace("GROUND_SLEEP", &sleep_script.display().to_string())
}

/// Write an executable helper script (`0700`).
fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
            .expect("make script executable");
    }
    path
}

/// Spawn a long-running daemon with detached output, guarded against leaks.
fn spawn_daemon(bin: &Path, envs: &[(&str, &str)]) -> ChildGuard {
    let mut command = Command::new(bin);
    for (key, value) in envs {
        command.env(key, value);
    }
    let child = command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|error| panic!("spawn {}: {error}", bin.display()));
    ChildGuard(child)
}

/// Write a private `hub/hub.yaml`; it is the only source of the Hub's bind address.
fn write_hub_yaml(home: &Path, port: u16) {
    let hub_dir = home.join("hub");
    std::fs::create_dir_all(&hub_dir).expect("create hub dir");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hub_dir, std::fs::Permissions::from_mode(0o700))
            .expect("private hub dir");
    }
    let path = hub_dir.join("hub.yaml");
    std::fs::write(&path, format!("bindAddr: 127.0.0.1:{port}\n")).expect("write hub.yaml");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .expect("private hub.yaml");
    }
}

/// Approve the single enrolled Worker, clearing the only default-on claim gate.
fn clear_trust_gates(cli: &Cli<'_>) {
    let worker_id = cli.run(&["--json", "workers", "list"])["workers"][0]["workerId"]
        .as_str()
        .expect("worker id")
        .to_owned();
    cli.run(&["--json", "workers", "approve", &worker_id]);
}

/// Poll the hub health endpoint until it answers `200 OK` (max 10s).
async fn wait_healthy(hub_url: &str) {
    let health = format!("{hub_url}/v1/health");
    let client = reqwest::Client::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(response) = client.get(&health).send().await {
            if response.status().is_success() {
                return;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("hub never healthy at {health}");
}

#[tokio::test]
async fn cross_process_hub_worker_cli_end_to_end() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).expect("create home");

    let port = free_port();
    let hub_url = format!("http://127.0.0.1:{port}");
    write_hub_yaml(&home, port);
    let mut hub_guard = spawn_daemon(
        &hub_bin,
        &[
            ("MYRLET_HOME", home.to_str().expect("utf-8 home")),
            ("MYRLET_ADMIN_TOKEN", ADMIN_TOKEN),
        ],
    );
    wait_healthy(&hub_url).await;
    let cli = Cli {
        bin: &cli_bin,
        home: &home,
        hub_url: &hub_url,
    };
    cli.register_capability("shell");

    // 1. Enroll a worker and grab its one-shot code.
    let enrolled = cli.run(&["--json", "workers", "enroll"]);
    let code = field(&enrolled, "enrollmentCode").and_then(serde_json::Value::as_str);
    let code = code.expect("enrollment code").to_owned();

    // 2. Pair the worker binary, then 3./4. write its config and validate it offline.
    run_worker(
        &worker_bin,
        &home,
        &["pair", "--hub-url", &hub_url, "--code", &code],
    );
    assert!(
        home.join("worker/credentials.json").exists(),
        "pair wrote no credentials"
    );
    let sleep_script = write_script(directory.path(), "sleep.sh", "#!/bin/sh\nexec sleep 30\n");
    myrlet_protocol::paths::write_private_file_atomic(
        &home.join("worker/worker.yaml"),
        worker_yaml(&hub_url, &sleep_script).as_bytes(),
    )
    .expect("write worker.yaml");
    run_worker(&worker_bin, &home, &["check-config"]);

    // 5. Start the daemon and wait until the hub reports it online.
    let mut worker_guard = spawn_daemon(&worker_bin, &[("MYRLET_HOME", home.to_str().unwrap())]);
    poll("the worker to come online", || {
        let listed = cli.run(&["--json", "workers", "list"]);
        (listed["workers"][0]["online"] == serde_json::json!(true)).then_some(())
    });
    clear_trust_gates(&cli);

    // 6. Submit authorizes work; the Worker claims it after a wakeup and runs it.
    let first = cli.submit("e2e-1", "E2E progress", "Write progress");
    let shown = poll("the submitted task to finish", || {
        let shown = cli.run(&["--json", "tasks", "show", &first]);
        (status(&shown) == "finished").then_some(shown)
    });
    let record = shown["task"].clone();
    assert_eq!(record["status"], "finished", "task: {record}");
    assert_eq!(record["slotId"], "slot-1");
    assert_eq!(
        record["progress"][0]["title"], "e2e progress ok",
        "the full detail carries the ordered steps: {record}"
    );
    assert_eq!(record["progress"][0]["status"], "done");
    let summary = cli.run(&["--json", "tasks", "list"]);
    let listed = summary["tasks"]
        .as_array()
        .expect("task summaries")
        .iter()
        .find(|task| task["id"] == first.as_str())
        .expect("the finished task summary");
    assert!(
        listed.get("progress").is_none(),
        "a list summary carries only progressSummary: {listed}"
    );
    assert_eq!(listed["progressSummary"]["resolvedSteps"], 1);
    assert_eq!(listed["progressSummary"]["totalSteps"], 1);
    assert_eq!(listed["progressSummary"]["percentage"], 100);

    // 7. Submit -> claim -> cancel while the Harness sleeps.
    let second = cli.submit("e2e-2", "E2E cancel", "Sleep");
    poll("the second task to be claimed", || {
        (status(&cli.run(&["--json", "tasks", "show", &second])) == "dispatched").then_some(())
    });
    let cancel = ["--json", "tasks", "cancel", &second, "--reason", "stop e2e"];
    let cancelled = cli.run(&cancel);
    assert_eq!(status(&cancelled), "cancelled", "cancel: {cancelled}");
    let shown = cli.run(&["--json", "tasks", "show", &second]);
    assert_eq!(status(&shown), "cancelled", "show 2: {shown}");

    // Once the Hub has the result, reading it requires no connection to the producer.
    poll("Markdown result to sync", || {
        (field(
            &cli.run(&["--json", "tasks", "show", &first]),
            "resultMarkdown",
        ) == Some(&json!("# Findings\n")))
        .then_some(())
    });
    shutdown(&mut worker_guard.0, "worker");
    assert_eq!(
        field(
            &cli.run(&["--json", "tasks", "show", &first]),
            "resultMarkdown"
        ),
        Some(&json!("# Findings\n"))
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
        umask 077
        task=""
        result=""
        while IFS= read -r line; do
          case "$line" in
            'Myrlet Task ID: '*) task="${line#Myrlet Task ID: }" ;;
            'Optionally write the final Markdown result '*) result="${line##* to }"; result="${result%%,*}" ;;
          esac
        done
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
    myrlet_protocol::ensure_private_dir(&home).expect("create home");

    let port = free_port();
    let hub_url = format!("http://127.0.0.1:{port}");
    write_hub_yaml(&home, port);
    let mut hub_guard = spawn_daemon(
        &hub_bin,
        &[
            ("MYRLET_HOME", home.to_str().expect("utf-8 home")),
            ("MYRLET_ADMIN_TOKEN", ADMIN_TOKEN),
        ],
    );
    wait_healthy(&hub_url).await;

    let cli = Cli {
        bin: &cli_bin,
        home: &home,
        hub_url: &hub_url,
    };
    cli.register_capability("shell");
    let enrolled = cli.run(&["--json", "workers", "enroll"]);
    let code = field(&enrolled, "enrollmentCode")
        .and_then(|code| code.as_str())
        .expect("enrollment code");
    run_worker(
        &worker_bin,
        &home,
        &["pair", "--hub-url", &hub_url, "--code", code],
    );
    myrlet_protocol::paths::write_private_file_atomic(
        &home.join("worker/worker.yaml"),
        done_yaml(&hub_url, &cli_bin, &home).as_bytes(),
    )
    .expect("write worker.yaml");
    let mut worker_guard = spawn_daemon(&worker_bin, &[("MYRLET_HOME", home.to_str().unwrap())]);
    poll("the worker to come online", || {
        let listed = cli.run(&["--json", "workers", "list"]);
        (listed["workers"][0]["online"] == serde_json::json!(true)).then_some(())
    });
    clear_trust_gates(&cli);

    let task = cli.submit("done-1", "Done via CLI", "Write the result");
    // `done` syncs the Result independently of Finish, so the Result can arrive while
    // the Task is still `dispatched`; wait for the Worker-observed exit separately.
    poll("the harness result to reach the Hub", || {
        let shown = cli.run(&["--json", "tasks", "show", &task]);
        (field(&shown, "resultMarkdown") == Some(&json!("# Harness result\n\n- done via CLI\n")))
            .then_some(())
    });
    poll("worker exit to finish the Task", || {
        let shown = cli.run(&["--json", "tasks", "show", &task]);
        (status(&shown) == "finished").then_some(())
    });

    // The Harness deleted its file; a later sync after Finish clears the Hub copy.
    let result_path = home.join("worker/tasks").join(&task).join("result.md");
    assert!(result_path.exists(), "harness wrote its result file");
    std::fs::remove_file(&result_path).expect("delete result file");
    let cleared = cli.run(&["result", "sync", &task, "--json"]);
    assert!(
        cleared["hubConfirmed"].as_bool() == Some(true),
        "sync confirmed: {cleared}"
    );
    poll("the Hub result to clear", || {
        (field(
            &cli.run(&["--json", "tasks", "show", &task]),
            "resultMarkdown",
        ) == Some(&serde_json::Value::Null))
        .then_some(())
    });

    shutdown(&mut worker_guard.0, "worker");
    shutdown(&mut hub_guard.0, "hub");
}
