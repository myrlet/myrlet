//! One disposable Hub + real Worker (one Harness Executor) + Admin CLI for a scenario.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::harness::{
    binaries, cli, enroll_and_pair, start_hub_on_port, start_hub_retrying, ChildGuard, Cli,
    ADMIN_TOKEN, SHARED_BOUNDARY,
};

/// Variables that would attach a launched Harness to a parent Claude Code session.
const PARENT_SESSION_VARS: &[&str] = &[
    "CLAUDECODE",
    "AI_AGENT",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
    "CLAUDE_AGENT_SDK_VERSION",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_CHILD_NOTES_DIR",
    "CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS",
    "CLAUDE_CODE_STARTER_READS_FOLDER_SETTINGS",
    "CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING",
];

pub(crate) struct RealEnv {
    pub(crate) kind: &'static str,
    pub(crate) dir: tempfile::TempDir,
    /// `MYRLET_REAL_KEEP=1` keeps the disposable directory for inspection.
    keep: bool,
    pub(crate) home: PathBuf,
    pub(crate) hub_url: String,
    port: u16,
    hub_bin: PathBuf,
    worker_bin: PathBuf,
    cli_bin: PathBuf,
    hub: Option<ChildGuard>,
    worker: Option<ChildGuard>,
    launches: usize,
    slots: u32,
    pub(crate) worker_id: String,
}

impl RealEnv {
    /// Start a Hub and one approved Worker whose single Executor is `kind`; `executor_extra`
    /// is appended to the Executor entry (for example `    sessionDir: /x\n`).
    pub(crate) async fn start(kind: &'static str, slots: u32, executor_extra: &str) -> Self {
        let (hub_bin, worker_bin, cli_bin) = binaries();
        let dir = tempfile::Builder::new()
            .prefix(&format!("myrlet-real-{kind}-"))
            .tempdir()
            .expect("temp dir");
        let home = dir.path().join("home");
        myrlet_protocol::ensure_private_dir(&home).expect("create home");
        let (hub, port) = start_hub_retrying(&hub_bin, &home).await;
        let hub_url = crate::harness::hub_url(port);
        let mut env = Self {
            kind,
            keep: std::env::var_os("MYRLET_REAL_KEEP").is_some(),
            dir,
            home,
            hub_url,
            port,
            hub_bin,
            worker_bin,
            cli_bin,
            hub: Some(hub),
            worker: None,
            launches: 0,
            slots,
            worker_id: String::new(),
        };
        enroll_and_pair(&env.cli(), &env.worker_bin, &env.home, &env.hub_url);
        env.write_worker_yaml(executor_extra);
        env.spawn_worker();
        let worker = env.cli().run(&["--json", "list", "workers"])["workers"][0].clone();
        env.worker_id = worker["workerId"].as_str().expect("worker id").to_owned();
        env.cli()
            .run(&["--json", "approve", &format!("worker:{}", env.worker_id)]);
        env
    }

    fn write_worker_yaml(&self, executor_extra: &str) {
        let yaml = format!(
            "hub: '{}'\nslots: {}\nexecutors:\n  - kind: {}\n{executor_extra}",
            self.hub_url, self.slots, self.kind
        );
        myrlet_protocol::write_private_file_atomic(
            &self.home.join("worker/worker.yaml"),
            yaml.as_bytes(),
        )
        .expect("write worker.yaml");
    }

    /// Gracefully restart the Worker with a new Executor entry suffix.
    pub(crate) fn restart_worker_with(&mut self, executor_extra: &str) {
        let mut worker = self.worker.take().expect("a running worker");
        crate::harness::terminate(&worker.0);
        crate::harness::wait_clean_exit(&mut worker.0, "worker", Duration::from_secs(40));
        crate::harness::poll("worker offline", Duration::from_secs(20), || {
            (!self.online()).then_some(())
        });
        self.write_worker_yaml(executor_extra);
        self.spawn_worker();
    }

    pub(crate) fn paths(&self) -> (&Path, &Path) {
        (&self.worker_bin, &self.cli_bin)
    }

    pub(crate) fn cli(&self) -> Cli<'_> {
        cli(&self.cli_bin, &self.home, &self.hub_url)
    }

    /// Spawn the Worker daemon (stderr kept in `worker-<n>.log`) and wait until it is online.
    pub(crate) fn spawn_worker(&mut self) {
        assert!(self.worker.is_none(), "one Worker at a time");
        self.launches += 1;
        let log = self
            .dir
            .path()
            .join(format!("worker-{}.log", self.launches));
        let log = std::fs::File::create(log).expect("worker log");
        // The Worker's tracing subscriber writes to stdout, so both streams share the log.
        let stderr = log.try_clone().expect("worker log clone");
        let mut command = Command::new(&self.worker_bin);
        for var in PARENT_SESSION_VARS {
            command.env_remove(var);
        }
        command
            .env("MYRLET_HOME", &self.home)
            .env(SHARED_BOUNDARY.0, SHARED_BOUNDARY.1)
            // `MYRLET_REAL_LOG` raises the Worker log level while investigating a scenario.
            .env(
                "RUST_LOG",
                std::env::var("MYRLET_REAL_LOG").unwrap_or_else(|_| "info".to_owned()),
            )
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(stderr);
        self.worker = Some(ChildGuard(command.spawn().expect("spawn worker")));
        crate::harness::poll("worker online", Duration::from_secs(20), || {
            self.online().then_some(())
        });
    }

    /// Whether this scenario's Worker (the first paired one) is online.
    pub(crate) fn online(&self) -> bool {
        let workers = self.cli().run(&["--json", "list", "workers"]);
        workers["workers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|worker| self.worker_id.is_empty() || worker["workerId"] == *self.worker_id)
            .any(|worker| worker["online"] == true)
    }

    /// SIGKILL the Worker: no drain, no reaping of its Harness groups.
    pub(crate) fn kill_worker(&mut self) {
        let mut guard = self.worker.take().expect("a running worker");
        guard.0.kill().expect("SIGKILL worker");
        guard.0.wait().expect("reap worker");
    }

    pub(crate) fn stop_hub(&mut self) {
        let mut guard = self.hub.take().expect("a running hub");
        crate::harness::shutdown(&mut guard.0, "hub");
    }

    pub(crate) async fn restart_hub(&mut self) {
        self.hub = Some(start_hub_on_port(&self.hub_bin, &self.home, self.port).await);
    }

    pub(crate) fn task_dir(&self, id: &str) -> PathBuf {
        self.home.join("worker/tasks").join(id)
    }

    pub(crate) fn events(&self, id: &str) -> Vec<u8> {
        std::fs::read(self.task_dir(id).join("events.jsonl")).unwrap_or_default()
    }

    /// The local Task record the Worker keeps (`task.json`).
    pub(crate) fn local_record(&self, id: &str) -> serde_json::Value {
        let bytes = std::fs::read(self.task_dir(id).join("task.json")).unwrap_or_default();
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null)
    }

    /// Submit one Task and return its ID.
    pub(crate) fn submit(&self, title: &str, prompt: &str, extra: &[&str]) -> String {
        let mut args = vec!["--json", "submit", "--title", title, "--prompt", prompt];
        args.extend(extra);
        let created = self.cli().run(&args);
        created["id"].as_str().expect("task id").to_owned()
    }

    /// The full Task record.
    pub(crate) fn task(&self, id: &str) -> serde_json::Value {
        self.cli().run(&["--json", "show", id])["task"].clone()
    }

    pub(crate) fn status(&self, id: &str) -> String {
        self.task(id)["status"].as_str().unwrap_or("").to_owned()
    }

    /// One live control command (`pause|resume|append|control`); the reply JSON whatever the
    /// exit status (a mutating request that is not accepted exits 1).
    pub(crate) fn control(&self, args: &[&str]) -> serde_json::Value {
        let started = Instant::now();
        let output = Command::new(&self.cli_bin)
            .arg("--json")
            .args(args)
            .env("MYRLET_HOME", &self.home)
            .env("MYRLET_HUB_URL", &self.hub_url)
            .env("MYRLET_ADMIN_TOKEN", ADMIN_TOKEN)
            .stdin(Stdio::null())
            .output()
            .expect("run myrlet control");
        let reply: serde_json::Value =
            serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
                serde_json::json!({
                    "cliError": String::from_utf8_lossy(&output.stderr).trim(),
                    "exit": output.status.code(),
                })
            });
        eprintln!(
            "[evidence] {} tasks {:?} -> {} in {:?}: {}",
            self.kind,
            args.first(),
            short(&reply),
            started.elapsed(),
            reply.get("state").map(short).unwrap_or_default(),
        );
        reply
    }

    /// Wait until `probe` yields, panicking with `what` after `limit`.
    pub(crate) fn wait<T>(
        &self,
        what: &str,
        limit: Duration,
        mut probe: impl FnMut() -> Option<T>,
    ) -> T {
        let started = Instant::now();
        let value = crate::harness::poll(what, limit, &mut probe);
        eprintln!(
            "[evidence] {}: {what} after {:?}",
            self.kind,
            started.elapsed()
        );
        value
    }

    /// Wait for `finished` and for the Worker to have acknowledged its local end.
    pub(crate) fn wait_finished(&self, id: &str, limit: Duration) -> serde_json::Value {
        self.wait("Task finished", limit, || {
            let task = self.task(id);
            (task["status"] == "finished").then_some(task)
        })
    }

    /// Wait until the Harness's stdout for `id` contains `marker`.
    pub(crate) fn wait_marker(&self, id: &str, marker: &str, limit: Duration) {
        self.wait(&format!("{marker} on stdout"), limit, || {
            String::from_utf8_lossy(&self.events(id))
                .contains(marker)
                .then_some(())
        });
    }

    /// Wait until `file` in the Task directory exists with at least `lines` lines.
    pub(crate) fn wait_file_lines(&self, id: &str, file: &str, lines: usize, limit: Duration) {
        self.wait(&format!("{file} has {lines} lines"), limit, || {
            (line_count(&self.task_dir(id).join(file)) >= lines).then_some(())
        });
    }

    /// The archive as the Hub serves it, once confirmed.
    pub(crate) async fn archive(&self, id: &str) -> Option<Vec<u8>> {
        let response = reqwest::Client::new()
            .get(format!("{}/v1/tasks/{id}/archive", self.hub_url))
            .bearer_auth(ADMIN_TOKEN)
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        response.bytes().await.ok().map(|bytes| bytes.to_vec())
    }

    /// Every Activity item of `id` in `seq` order.
    pub(crate) fn activity(&self, id: &str) -> Vec<serde_json::Value> {
        let mut items = Vec::new();
        let mut after: Option<i64> = None;
        loop {
            let after_arg = after.map(|seq| seq.to_string());
            let mut args = vec!["--json", "activity", id, "--limit", "200"];
            if let Some(after) = after_arg.as_deref() {
                args.extend(["--after", after]);
            }
            let page = self.cli().run(&args);
            let batch = page["items"].as_array().cloned().unwrap_or_default();
            if batch.is_empty() {
                return items;
            }
            after = batch.last().and_then(|item| item["seq"].as_i64());
            items.extend(batch);
        }
    }
}

impl Drop for RealEnv {
    fn drop(&mut self) {
        // A graceful Worker shutdown reaps its own Harness groups; then sweep anything left.
        if let Some(mut worker) = self.worker.take() {
            crate::harness::terminate(&worker.0);
            let deadline = Instant::now() + Duration::from_secs(40);
            while Instant::now() < deadline && worker.0.try_wait().ok().flatten().is_none() {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        for group in recorded_groups(&self.home.join("worker/tasks")) {
            // SAFETY: killpg takes a process-group ID and a signal; no pointers.
            unsafe { libc::killpg(group, libc::SIGKILL) };
        }
        if let Some(mut hub) = self.hub.take() {
            crate::harness::terminate(&hub.0);
            let _ = hub.0.wait();
        }
        if self.keep {
            let kept = std::mem::replace(&mut self.dir, tempfile::tempdir().expect("temp dir"));
            eprintln!("[evidence] {}: kept {}", self.kind, kept.keep().display());
        }
    }
}

/// Process groups named by every local `task.json` `executionRef` that are still alive.
pub(crate) fn recorded_groups(tasks: &Path) -> Vec<libc::pid_t> {
    let Ok(entries) = std::fs::read_dir(tasks) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| std::fs::read(entry.path().join("task.json")).ok())
        .filter_map(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .filter_map(|record| group_of(&record))
        .filter(|group| group_alive(*group))
        .collect()
}

/// The process-group ID encoded in a local record's `executionRef`.
pub(crate) fn group_of(record: &serde_json::Value) -> Option<libc::pid_t> {
    // `pg:<boot id>:<process-group id>:<leader start time>`
    let reference = record["executionRef"].as_str()?;
    let mut fields = reference.split(':');
    (fields.next()? == "pg").then_some(())?;
    fields
        .nth(1)?
        .parse::<libc::pid_t>()
        .ok()
        .filter(|pid| *pid > 1)
}

pub(crate) fn group_alive(group: libc::pid_t) -> bool {
    // SAFETY: signal 0 only checks existence and permission.
    unsafe { libc::killpg(group, 0) == 0 }
}

pub(crate) fn line_count(path: &Path) -> usize {
    std::fs::read_to_string(path).map_or(0, |text| text.lines().count())
}

/// `outcome`/`delivery`/`reason` (or the CLI error) of one reply, for evidence lines.
pub(crate) fn short(reply: &serde_json::Value) -> String {
    if let Some(error) = reply.get("cliError") {
        return format!("cli error {error}");
    }
    let field = |name: &str| reply[name].as_str().unwrap_or("-").to_owned();
    if reply.get("condition").is_some() {
        return format!(
            "condition={} turnActive={} held={} queued={} waitRemainingMs={}",
            field("condition"),
            reply["turnActive"],
            reply["heldMessages"],
            reply["queuedMessages"],
            reply["waitRemainingMs"]
        );
    }
    format!(
        "outcome={} delivery={} reason={}",
        field("outcome"),
        field("delivery"),
        field("reason")
    )
}
