//! Shared fixtures for the one Worker integration-test binary: a stub Hub, a disposable
//! home, process probes, and the runtime boot/stop lifecycle. A helper a given topic module
//! does not touch is still part of the shared fixture surface rather than dead code.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use base64::Engine;
use flate2::write::GzEncoder;
use flate2::Compression;
use futures::{SinkExt, StreamExt};
use myrlet_protocol::{
    ensure_private_dir, sha256_hex, write_private_file_atomic, ActivityItem, ActivityUploadReceipt,
    ActivityUploadRequest, ArchiveChunkReceipt, ArchiveChunkRequest, ArchiveFinalizeReceipt,
    ArchiveFinalizeRequest, ArtifactChunkRequest, ArtifactRegistrationRequest,
    ArtifactUploadReceipt, LinkRegistrationReceipt, LinkRegistrationRequest, MyrletHome, RunRecord,
};
use myrlet_protocol::{
    ClaimTaskRequest, ClaimTaskResponse, FinishReceipt, FinishReportRequest, ProgressFileDocument,
    ProgressReceipt, ProgressReportRequest, ResultReceipt, ResultReportRequest, SlotId, TaskId,
    TaskRecord, TaskStatus, WorkerId, WorkerResultView, CONNECTION_ID_HEADER,
    WORKER_PROTOCOL_VERSION,
};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::sync::Mutex;

use myrlet_worker::TaskStore;

pub mod interactive;
use myrlet_worker_daemon::credentials::{save_credentials, WorkerCredentials};
use myrlet_worker_daemon::runtime::WorkerRuntime;
use myrlet_worker_daemon::WorkerConfig;
use tokio::sync::watch;

pub const WORKER_ID: &str = "wkr_000000000000";
pub const CREDENTIAL: &str = "test-worker-credential";
pub const CONNECTION_ID: &str = "conn_stub";

/// The Hub's shared request-body bound echoed by the stub, so an oversized Activity upload
/// is rejected with `413` exactly as the real Hub would reject it.
pub const MAX_BODY_BYTES: usize = myrlet_protocol::MAX_REQUEST_BODY_BYTES;

/// One HTTP write the Worker posted to the stub Hub.
#[derive(Debug, Clone, PartialEq)]
pub enum Report {
    Progress {
        task_id: String,
        connection_id: Option<String>,
        report: ProgressFileDocument,
    },
    Finish {
        task_id: String,
        connection_id: Option<String>,
    },
    Result {
        task_id: String,
        connection_id: Option<String>,
        observed_at_ms: i64,
        text: Option<String>,
        /// The stub already held exactly this digest before the request.
        duplicate: bool,
    },
    Activity {
        task_id: String,
        connection_id: Option<String>,
        items: Vec<ActivityItem>,
        run: Option<RunRecord>,
        summary: Option<String>,
        /// Encoded request-body length, so a test can assert the upload stayed within bounds.
        body_bytes: usize,
        /// The stub accepted (stored) the batch; a rejected oversized request is `false`.
        accepted: bool,
    },
    /// One `/v1/workers/claim` attempt, whether it won or lost.
    Claim {
        task_id: String,
        slot_id: String,
        connection_id: Option<String>,
    },
    /// One `GET .../result` comparison read.
    ReadResult { task_id: String },
    /// One confirmed compressed stdout archive, with the declared uncompressed facts.
    Archive {
        task_id: String,
        compressed: Vec<u8>,
        raw_length: u64,
        raw_sha256: String,
    },
}

/// How the stub answers Deliverable Artifact/Link routes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DeliverableMode {
    /// Accept and acknowledge every operation.
    #[default]
    Success,
    /// Answer every operation with a retryable server error.
    Transient,
    /// Reject every operation permanently with a conflict.
    Reject,
}

#[derive(Clone)]
struct ConfirmedArchive {
    compressed: Vec<u8>,
    raw_length: u64,
    raw_sha256: String,
}

#[derive(Clone)]
struct HubState {
    reports: UnboundedSender<Report>,
    frames: UnboundedSender<Value>,
    outbound: Arc<Mutex<UnboundedReceiver<Value>>>,
    authorized: UnboundedSender<bool>,
    /// The one live connection token; a write with any other value is `409 StaleWrite`.
    current_connection: Arc<std::sync::Mutex<String>>,
    result_gate: Option<(Arc<tokio::sync::Notify>, StatusCode)>,
    /// The first gated Result write has already consumed the gate.
    result_gate_used: Arc<AtomicBool>,
    /// Hold a successful Progress response after its report has been observed.
    progress_gate: Option<Arc<tokio::sync::Notify>>,
    /// Truncate the first claim acknowledgement after committing the Task.
    lose_first_claim_reply: Arc<Mutex<bool>>,
    /// Commit the first claim but answer with a different Task ID (a mismatched reply).
    mismatch_first_claim: Arc<AtomicBool>,
    /// Refuse the first claim with `409 ContextSnapshotTooLarge`, committing nothing.
    oversize_first_claim: Arc<AtomicBool>,
    /// The committed Task, replayed to the owning Worker on a repeated claim.
    committed: Arc<Mutex<Option<TaskRecord>>>,
    /// Hold one successful claim response until `claim_held` is cleared.
    claim_gate: Option<Arc<tokio::sync::Notify>>,
    claim_held: Arc<AtomicBool>,
    /// Refuse every claim as if another Worker already held the Task.
    claim_refused: bool,
    /// Fail every `/finish`, so only a cancellation ACK can end handling.
    finish_fails: bool,
    /// The claim-captured Prompts and definition the stub answers every claim with.
    claim_fixture: Arc<Mutex<Option<ClaimFixture>>>,
    /// The Executor kind the Hub resolves for a claim.
    executor_kind: myrlet_protocol::ExecutorKind,
    /// An authorized Session preference the claim reply carries, if any.
    session_reuse: Option<myrlet_protocol::AuthorizedSessionReuse>,
    /// Return a server error for the first N Progress writes (a lost acknowledgement).
    progress_failures: Arc<AtomicUsize>,
    /// Reject or ambiguously fail the Nth Activity request (1-based attempt index).
    activity_fail_at: Option<(usize, StatusCode)>,
    activity_attempts: Arc<AtomicUsize>,
    /// The digest the stub currently stores as the Task's Result.
    result_sha: Arc<std::sync::Mutex<Option<String>>>,
    /// Answer a Result write with `200` and a body that is not a Result receipt.
    malformed_result_reply: bool,
    /// Compressed archive chunks received per Task, assembled on finalization.
    archives: Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>>,
    /// An archive the Hub has already confirmed and therefore never accepts new bytes for.
    initial_archive: Option<Arc<ConfirmedArchive>>,
    /// Refuse every archive chunk/finalize request, modelling an interrupted transfer.
    archive_fails: Arc<AtomicBool>,
    /// Number of archive chunk requests observed, so a test can wait for an attempt.
    archive_attempts: Arc<AtomicUsize>,
    /// Hub-authoritative archive stamps returned by `GET /v1/tasks/{id}`.
    archived_at_ms: Arc<std::sync::Mutex<std::collections::HashMap<String, i64>>>,
    /// How Deliverable Artifact/Link writes are answered.
    deliverable_mode: DeliverableMode,
    /// Declared size and acknowledged prefix per stub Artifact.
    deliverable_artifacts: Arc<std::sync::Mutex<std::collections::HashMap<String, (u64, u64)>>>,
}

/// A running stub Hub with channels for observing and driving one Worker.
pub struct StubHub {
    pub url: String,
    reports: UnboundedReceiver<Report>,
    frames: UnboundedReceiver<Value>,
    outbound: UnboundedSender<Value>,
    authorized: UnboundedReceiver<bool>,
    claim_gate: Option<Arc<tokio::sync::Notify>>,
    claim_held: Arc<AtomicBool>,
    current_connection: Arc<std::sync::Mutex<String>>,
    archive_fails: Arc<AtomicBool>,
    archive_attempts: Arc<AtomicUsize>,
    /// Hub-authoritative archive stamps returned to the Worker's Task read.
    archived_at_ms: Arc<std::sync::Mutex<std::collections::HashMap<String, i64>>>,
    /// Keep at most a small number of stub-Hub scenarios alive at once. The suite spawns many
    /// real Worker runtimes and processes; without a cap, a highly parallel test runner starves
    /// them and unrelated report/claim waits time out.
    _serial: tokio::sync::OwnedSemaphorePermit,
}

impl StubHub {
    /// The Worker's WSS upgrade presented the expected bearer credential.
    pub async fn expect_authorized(&mut self) {
        let authorized = tokio::time::timeout(Duration::from_secs(5), self.authorized.recv())
            .await
            .expect("worker never upgraded the WSS connection")
            .expect("authorization channel closed");
        assert!(
            authorized,
            "worker WSS upgrade missed the bearer credential"
        );
    }

    /// Answer the Worker's handshake: confirm the bearer credential, require its
    /// `worker.hello`, and send the default `hub.welcome`.
    ///
    /// Tests that assert the hello payload or need a non-default welcome keep the three
    /// steps explicit; every other test calls this.
    pub async fn complete_handshake(&mut self) {
        self.expect_authorized().await;
        assert_eq!(self.next_frame().await["kind"], "worker.hello");
        self.send_frame(welcome_frame());
    }

    /// Next frame the Worker sent.
    pub async fn next_frame(&mut self) -> Value {
        self.next_frame_within(Duration::from_secs(5)).await
    }

    /// Complete a handshake for a Worker that connected after an earlier one shut down.
    ///
    /// Frames such as a late `worker.bye` or heartbeat from the closed connection may still
    /// be queued; skip them until the new `worker.hello`.
    pub async fn complete_restart_handshake(&mut self) {
        self.expect_authorized().await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let frame = tokio::time::timeout(remaining, self.frames.recv())
                .await
                .expect("worker never completed the restart handshake")
                .expect("frame channel closed");
            if frame["kind"] == "worker.hello" {
                break;
            }
        }
        self.send_frame(welcome_frame());
    }

    pub async fn next_frame_within(&mut self, timeout: Duration) -> Value {
        tokio::time::timeout(timeout, self.frames.recv())
            .await
            .expect("worker sent no frame")
            .expect("frame channel closed")
    }

    /// Push one Hub frame to the Worker.
    pub fn send_frame(&self, frame: Value) {
        self.outbound.send(frame).expect("worker socket closed");
    }

    /// Next HTTP write the Worker posted.
    pub async fn next_report(&mut self) -> Report {
        tokio::time::timeout(Duration::from_secs(60), self.reports.recv())
            .await
            .expect("worker posted no report")
            .expect("report channel closed")
    }

    /// Let a claim held by [`start_with_held_claim`] return its committed response.
    pub fn release_claim(&self) {
        self.claim_held.store(false, Ordering::SeqCst);
        if let Some(gate) = &self.claim_gate {
            gate.notify_one();
        }
    }

    /// The token the next `hub.welcome` advertises and the Hub currently accepts.
    pub fn connection_id(&self) -> String {
        self.current_connection.lock().unwrap().clone()
    }

    /// Supersede the live connection token; the old token is now `409 StaleWrite`.
    pub fn rotate_connection(&self, next: &str) {
        *self.current_connection.lock().unwrap() = next.to_owned();
    }

    /// Fail or allow archive chunk/finalize requests.
    pub fn set_archive_fails(&self, fails: bool) {
        self.archive_fails.store(fails, Ordering::SeqCst);
    }

    /// Number of archive chunk requests the stub has observed.
    pub fn archive_attempts(&self) -> usize {
        self.archive_attempts.load(Ordering::SeqCst)
    }

    /// Make the stub report this Task as Archived at `archived_at_ms`.
    pub fn set_archived_at_ms(&self, task_id: &str, archived_at_ms: i64) {
        self.archived_at_ms
            .lock()
            .unwrap()
            .insert(task_id.to_owned(), archived_at_ms);
    }

    /// Send `hub.welcome` advertising the current token with the given timings.
    pub fn send_welcome(&self, heartbeat_interval_ms: u64, lease_ttl_ms: u64) {
        let connection_id = self.connection_id();
        self.send_frame(welcome_frame_with(
            &connection_id,
            heartbeat_interval_ms,
            lease_ttl_ms,
        ));
    }

    /// A `task.cancel` frame for one Task.
    pub fn cancel_frame(&self, task_id: &str) -> Value {
        hub_frame(
            "task.cancel",
            json!({ "taskId": task_id, "reason": "test cancel" }),
        )
    }

    /// Drain pending reports and report whether any of them was a Finish.
    pub fn saw_finish(&mut self) -> bool {
        let mut seen = false;
        while let Ok(report) = self.reports.try_recv() {
            seen |= matches!(report, Report::Finish { .. });
        }
        seen
    }

    /// Drain pending Worker frames and report whether any was a `task.cancelled`.
    pub fn saw_cancelled(&mut self) -> bool {
        let mut seen = false;
        while let Ok(frame) = self.frames.try_recv() {
            seen |= frame["kind"] == "task.cancelled";
        }
        seen
    }

    /// Drain pending reports and report whether any of them was an Activity upload.
    pub fn saw_activity(&mut self) -> bool {
        let mut seen = false;
        while let Ok(report) = self.reports.try_recv() {
            seen |= matches!(report, Report::Activity { .. });
        }
        seen
    }
}

/// A temporary `MYRLET_HOME` with its private `worker/` directory already created.
pub fn temp_home() -> (tempfile::TempDir, MyrletHome) {
    let directory = tempfile::tempdir().expect("temp dir");
    let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
    ensure_private_dir(&home.worker_dir()).expect("worker dir");
    (directory, home)
}

/// Write `yaml` as the private `worker.yaml` under `home`.
pub fn write_config(home: &MyrletHome, yaml: &str) {
    write_private_file_atomic(&home.worker_config(), yaml.as_bytes()).expect("write config");
}

/// Write an executable helper script (`0700`) and return its path.
pub fn write_script(dir: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
    std::fs::create_dir_all(dir).expect("create script dir");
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

/// Whether a process with `pid` currently exists.
#[cfg(unix)]
pub fn process_alive(pid: i32) -> bool {
    // SAFETY: `kill(pid, 0)` only probes for the process; it accesses no memory.
    let result = unsafe { libc::kill(pid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Kill the owned process-group leader if the test fails before it is observed gone.
#[cfg(unix)]
pub struct KillOnDrop(pub i32);
#[cfg(unix)]
impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if process_alive(self.0) {
            // SAFETY: negative pid targets the harness group; `kill` has no memory preconditions.
            unsafe { libc::kill(-self.0, libc::SIGKILL) };
            // SAFETY: as above; also covers a leader that left its own group.
            unsafe { libc::kill(self.0, libc::SIGKILL) };
        }
    }
}

/// One Worker runtime started over a fresh home and the stub Hub.
pub struct Running {
    /// Kept alive so the home outlives the runtime.
    _directory: tempfile::TempDir,
    pub home: MyrletHome,
    shutdown: watch::Sender<bool>,
    worker: tokio::task::JoinHandle<Result<(), myrlet_worker_daemon::RuntimeError>>,
}

impl Running {
    /// Signal shutdown and require a clean exit inside the product's drain bound.
    pub async fn stop(self) {
        stop_worker(self.worker, self.shutdown).await;
    }
}

/// Write the config, store credentials, and start one Worker runtime against `hub`.
pub fn boot(hub: &StubHub, yaml: &str) -> Running {
    assert!(!hub.url.is_empty(), "the stub Hub has a URL");
    let (directory, home) = temp_home();
    boot_in(directory, home, yaml, None)
}

/// Like [`boot`], with `adapter` installed for `kind` before the runtime starts.
pub fn boot_with_adapter(
    hub: &StubHub,
    yaml: &str,
    kind: myrlet_protocol::ExecutorKind,
    adapter: Arc<dyn myrlet_worker::ExecutorAdapter>,
) -> Running {
    assert!(!hub.url.is_empty(), "the stub Hub has a URL");
    let (directory, home) = temp_home();
    boot_in(directory, home, yaml, Some((kind, adapter)))
}

/// Start one Worker runtime over an existing home (for example one seeded with records).
pub fn boot_in(
    directory: tempfile::TempDir,
    home: MyrletHome,
    yaml: &str,
    adapter: Option<(
        myrlet_protocol::ExecutorKind,
        Arc<dyn myrlet_worker::ExecutorAdapter>,
    )>,
) -> Running {
    write_config(&home, yaml);
    save_credentials(&home.worker_credentials(), &credentials()).expect("credentials");
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home.clone(), config, credentials()).expect("runtime");
    if let Some((kind, adapter)) = adapter {
        runtime.install_adapter(kind, adapter);
    }
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });
    Running {
        _directory: directory,
        home,
        shutdown,
        worker,
    }
}

/// Poll `probe` until it is true or `limit` elapses; returns the final value.
pub async fn eventually(mut probe: impl FnMut() -> bool, limit: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + limit;
    while tokio::time::Instant::now() < deadline {
        if probe() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    probe()
}

/// Start the stub Hub in its default mode.
pub async fn start() -> StubHub {
    launch(Options::default()).await
}

/// A stub Hub that accepts, retries, or permanently rejects Deliverable writes.
pub async fn start_with_deliverable_mode(mode: DeliverableMode) -> StubHub {
    launch(Options {
        deliverable_mode: mode,
        ..Options::default()
    })
    .await
}

/// A stub Hub whose first welcome advertises a stale connection token, so the first Progress
/// write is rejected and the Worker must reconnect and retry with the new one.
pub async fn start_with_stale_first_connection() -> StubHub {
    launch(Options {
        stale_first_connection: true,
        ..Options::default()
    })
    .await
}

/// Hold Result A until the test releases a gateway timeout while WSS stays connected.
pub async fn start_with_result_timeout(gate: Arc<tokio::sync::Notify>) -> StubHub {
    launch(Options {
        result_gate: Some((gate, StatusCode::GATEWAY_TIMEOUT)),
        ..Options::default()
    })
    .await
}

/// Gate a Result write with `gate` and release it with an OK response.
pub async fn start_with_result_gate(gate: Arc<tokio::sync::Notify>) -> StubHub {
    launch(Options {
        result_gate: Some((gate, StatusCode::OK)),
        ..Options::default()
    })
    .await
}

/// Start a stub Hub whose first claim commits and then truncates its acknowledgement.
pub async fn start_with_lost_claim_reply() -> StubHub {
    launch(Options {
        lose_first_claim_reply: true,
        ..Options::default()
    })
    .await
}

/// Start a stub Hub whose first claim commits the requested Task but replies with a different
/// Task ID, so the Worker must treat the admission as ambiguous and replay the claim.
pub async fn start_with_mismatched_first_claim() -> StubHub {
    launch(Options {
        mismatch_first_claim: true,
        ..Options::default()
    })
    .await
}

/// Start a stub Hub that refuses the first claim because its complete Context is too large,
/// then commits later claims as usual (the operator shortened a Prompt in between).
pub async fn start_with_oversized_first_claim() -> StubHub {
    launch(Options {
        oversize_first_claim: true,
        ..Options::default()
    })
    .await
}

/// Start a stub Hub whose claims are always refused as already held by another Worker.
pub async fn start_with_refused_claim() -> StubHub {
    launch(Options {
        claim_refused: true,
        ..Options::default()
    })
    .await
}

/// Start a stub Hub that answers a Result write with an undecodable success body.
pub async fn start_with_malformed_result_reply() -> StubHub {
    launch(Options {
        malformed_result_reply: true,
        ..Options::default()
    })
    .await
}

/// Start a stub Hub that accepts claims and cancellations but fails every `/finish`.
pub async fn start_with_failing_finish() -> StubHub {
    launch(Options {
        finish_fails: true,
        ..Options::default()
    })
    .await
}

/// Hold one claim response until the test releases it.
pub async fn start_with_held_claim() -> StubHub {
    let gate = Arc::new(tokio::sync::Notify::new());
    launch(Options {
        claim_gate: Some(gate),
        ..Options::default()
    })
    .await
}

/// Hold one claim response until the test releases it, resolving the committed Task as
/// `codex`.
pub async fn start_with_held_codex_claim() -> StubHub {
    let gate = Arc::new(tokio::sync::Notify::new());
    launch(Options {
        claim_gate: Some(gate),
        executor_kind: Some(myrlet_protocol::ExecutorKind::Codex),
        ..Options::default()
    })
    .await
}

fn empty_context() -> myrlet_protocol::ClaimContextSnapshot {
    myrlet_protocol::ClaimContextSnapshot {
        space_id: myrlet_protocol::SpaceId::new("general"),
        worker_id: WorkerId::new(WORKER_ID),
        hub_prompt: None,
        space_prompt: None,
        worker_prompt: None,
    }
}

/// The claim-captured Prompts and Task definition the stub Hub answers with.
///
/// The three Prompt texts and the definition are stored together, exactly like the Hub's
/// first-committed-claim snapshot. A test may replace the fixture after the first claim to
/// prove a replay cannot change the Worker's stored copy.
#[derive(Clone, Default)]
pub struct ClaimFixture {
    pub space_id: String,
    pub hub_prompt: Option<String>,
    pub space_prompt: Option<String>,
    pub worker_prompt: Option<String>,
    pub title: String,
    pub task_prompt: String,
}

impl ClaimFixture {
    fn space_id(&self) -> &str {
        if self.space_id.is_empty() {
            "general"
        } else {
            &self.space_id
        }
    }

    fn snapshot(&self) -> myrlet_protocol::ClaimContextSnapshot {
        myrlet_protocol::ClaimContextSnapshot {
            space_id: self.space_id().into(),
            worker_id: WorkerId::new(WORKER_ID),
            hub_prompt: self.hub_prompt.clone(),
            space_prompt: self.space_prompt.clone(),
            worker_prompt: self.worker_prompt.clone(),
        }
    }

    fn apply(&self, task: &mut TaskRecord) {
        task.task.space_id = self.space_id().into();
        if !self.title.is_empty() {
            task.task.title = self.title.clone();
        }
        if !self.task_prompt.is_empty() {
            task.task.prompt = self.task_prompt.clone();
        }
    }
}

pub async fn start_with_claim_fixture(
    kind: myrlet_protocol::ExecutorKind,
    fixture: ClaimFixture,
) -> StubHub {
    launch(Options {
        executor_kind: Some(kind),
        claim_fixture: Some(fixture),
        ..Options::default()
    })
    .await
}

/// Start a stub Hub whose committed claim resolves `claude` and carries an authorized
/// `sessionReuse` for `session_id`.
pub async fn start_with_claude_session_reuse(session_id: &str) -> StubHub {
    launch(Options {
        executor_kind: Some(myrlet_protocol::ExecutorKind::Claude),
        session_reuse: Some(myrlet_protocol::AuthorizedSessionReuse {
            session_id: session_id.to_owned(),
            session_source_task_id: myrlet_protocol::TaskId::new("task_source"),
        }),
        ..Options::default()
    })
    .await
}

/// Resolve claims as the `claude` Executor kind.
pub async fn start_with_claude_executor() -> StubHub {
    launch(Options {
        executor_kind: Some(myrlet_protocol::ExecutorKind::Claude),
        ..Options::default()
    })
    .await
}

/// Start a stub Hub whose first `count` Progress writes answer with a server error while
/// still observing the request, as if the acknowledgement were lost after storage.
pub async fn start_with_lost_progress_ack(count: usize) -> StubHub {
    launch(Options {
        progress_failures: count,
        ..Options::default()
    })
    .await
}

/// Observe the Progress report, then hold its successful response until released.
pub async fn start_with_progress_gate(gate: Arc<tokio::sync::Notify>) -> StubHub {
    launch(Options {
        progress_gate: Some(gate),
        ..Options::default()
    })
    .await
}

/// Fail the `attempt`-th (1-based) Activity request with `status`. A `413` is rejected before
/// storage; every other status is observed/accepted first, modelling a lost acknowledgement.
pub async fn start_with_activity_failure(attempt: usize, status: StatusCode) -> StubHub {
    launch(Options {
        activity_fail_at: Some((attempt, status)),
        ..Options::default()
    })
    .await
}

/// Start a stub Hub that already holds `text` as its Result, so an identical replay is a
/// duplicate rather than a new value.
pub async fn start_with_result_state(text: &str) -> StubHub {
    launch(Options {
        initial_result: Some(text.to_owned()),
        ..Options::default()
    })
    .await
}

/// Start a stub Hub whose archive chunk and finalize requests fail, modelling an interrupted
/// upload that must converge on a later attempt (including after a Worker restart).
pub async fn start_with_archive_failure() -> StubHub {
    launch(Options {
        archive_fails: true,
        ..Options::default()
    })
    .await
}

/// Start a stub Hub that already holds a confirmed archive for a different stdout stream.
/// Chunk receipts report the immutable archive as confirmed, and finalization conflicts unless
/// the Worker's declared uncompressed facts match the confirmed stream.
pub async fn start_with_confirmed_archive(raw: &[u8]) -> StubHub {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    std::io::Write::write_all(&mut encoder, raw).expect("gzip fixture");
    let compressed = encoder.finish().expect("gzip fixture");
    launch(Options {
        initial_archive: Some(ConfirmedArchive {
            compressed,
            raw_length: raw.len() as u64,
            raw_sha256: sha256_hex(raw),
        }),
        ..Options::default()
    })
    .await
}

#[derive(Default)]
struct Options {
    claim_fixture: Option<ClaimFixture>,
    stale_first_connection: bool,
    result_gate: Option<(Arc<tokio::sync::Notify>, StatusCode)>,
    progress_gate: Option<Arc<tokio::sync::Notify>>,
    lose_first_claim_reply: bool,
    mismatch_first_claim: bool,
    oversize_first_claim: bool,
    claim_gate: Option<Arc<tokio::sync::Notify>>,
    claim_refused: bool,
    finish_fails: bool,
    executor_kind: Option<myrlet_protocol::ExecutorKind>,
    /// An authorized Session preference the claim reply carries, if any.
    session_reuse: Option<myrlet_protocol::AuthorizedSessionReuse>,
    progress_failures: usize,
    activity_fail_at: Option<(usize, StatusCode)>,
    /// A Result the stub already holds, so a replay is answered as a duplicate.
    initial_result: Option<String>,
    /// Answer a Result write with `200` and a body that is not a Result receipt.
    malformed_result_reply: bool,
    /// Refuse archive chunk/finalize requests.
    archive_fails: bool,
    /// An archive the Hub has already confirmed, with the facts it was confirmed under.
    initial_archive: Option<ConfirmedArchive>,
    /// How Deliverable Artifact/Link writes are answered.
    deliverable_mode: DeliverableMode,
}

async fn launch(options: Options) -> StubHub {
    static SERIAL: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> = std::sync::OnceLock::new();
    let serial = Arc::clone(SERIAL.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(2))))
        .acquire_owned()
        .await
        .expect("stub-Hub test slot");
    let (reports_tx, reports) = mpsc::unbounded_channel();
    let (frames_tx, frames) = mpsc::unbounded_channel();
    let (outbound_tx, outbound) = mpsc::unbounded_channel();
    let (authorized_tx, authorized) = mpsc::unbounded_channel();
    let claim_held = Arc::new(AtomicBool::new(options.claim_gate.is_some()));
    let current_connection = Arc::new(std::sync::Mutex::new(initial_connection(&options)));
    let archive_fails = Arc::new(AtomicBool::new(options.archive_fails));
    let archive_attempts = Arc::new(AtomicUsize::new(0));
    let archived_at_ms = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
    let state = HubState {
        reports: reports_tx,
        frames: frames_tx,
        outbound: Arc::new(Mutex::new(outbound)),
        authorized: authorized_tx,
        current_connection: Arc::clone(&current_connection),
        result_gate: options.result_gate,
        result_gate_used: Arc::new(AtomicBool::new(false)),
        progress_gate: options.progress_gate,
        lose_first_claim_reply: Arc::new(Mutex::new(options.lose_first_claim_reply)),
        mismatch_first_claim: Arc::new(AtomicBool::new(options.mismatch_first_claim)),
        oversize_first_claim: Arc::new(AtomicBool::new(options.oversize_first_claim)),
        committed: Arc::default(),
        claim_gate: options.claim_gate.clone(),
        claim_held: Arc::clone(&claim_held),
        claim_refused: options.claim_refused,
        finish_fails: options.finish_fails,
        claim_fixture: Arc::new(Mutex::new(options.claim_fixture)),
        executor_kind: options
            .executor_kind
            .unwrap_or(myrlet_protocol::ExecutorKind::Process),
        session_reuse: options.session_reuse,
        progress_failures: Arc::new(AtomicUsize::new(options.progress_failures)),
        activity_fail_at: options.activity_fail_at,
        activity_attempts: Arc::new(AtomicUsize::new(0)),
        result_sha: Arc::new(std::sync::Mutex::new(
            options
                .initial_result
                .as_deref()
                .map(myrlet_protocol::result_sha256),
        )),
        malformed_result_reply: options.malformed_result_reply,
        archives: Arc::default(),
        initial_archive: options.initial_archive.map(Arc::new),
        archive_fails: Arc::clone(&archive_fails),
        archive_attempts: Arc::clone(&archive_attempts),
        archived_at_ms: Arc::clone(&archived_at_ms),
        deliverable_mode: options.deliverable_mode,
        deliverable_artifacts: Arc::default(),
    };
    let router = Router::new()
        .route("/v1/workers/connect", get(ws_handler))
        .route("/v1/workers/claim", post(claim))
        .route("/v1/worker/tasks/:task_id/progress", post(progress))
        .route("/v1/worker/tasks/:task_id/finish", post(finish))
        .route("/v1/worker/tasks/:task_id/activity", post(activity))
        .route(
            "/v1/worker/tasks/:task_id/archive/chunks",
            post(archive_chunks),
        )
        .route(
            "/v1/worker/tasks/:task_id/archive/finalize",
            post(archive_finalize),
        )
        .route(
            "/v1/worker/tasks/:task_id/result",
            get(read_result).post(result),
        )
        .route(
            "/v1/worker/tasks/:task_id/deliverable/artifacts/:artifact_id",
            put(artifact_put).delete(artifact_delete),
        )
        .route(
            "/v1/worker/tasks/:task_id/deliverable/artifacts/:artifact_id/chunks",
            post(artifact_chunk),
        )
        .route(
            "/v1/worker/tasks/:task_id/deliverable/artifacts/:artifact_id/finalize",
            post(artifact_finalize),
        )
        .route(
            "/v1/worker/tasks/:task_id/deliverable/links/:link_id",
            put(link_put).delete(link_delete),
        )
        .route("/v1/tasks/:task_id", get(task_read))
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind stub hub");
    let address = listener.local_addr().expect("stub address");
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    StubHub {
        url: format!("http://{address}"),
        reports,
        frames,
        outbound: outbound_tx,
        authorized,
        claim_gate: options.claim_gate,
        claim_held,
        current_connection,
        archive_fails,
        archive_attempts,
        archived_at_ms,
        _serial: serial,
    }
}

fn initial_connection(options: &Options) -> String {
    if options.stale_first_connection {
        // The first welcome intentionally advertises conn_superseded; the Hub must already
        // accept only conn_fresh so the stale-write scenario cannot depend on a race.
        "conn_fresh".to_owned()
    } else {
        CONNECTION_ID.to_owned()
    }
}

fn bearer_ok(headers: &HeaderMap) -> bool {
    headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == format!("Bearer {CREDENTIAL}"))
}

fn connection_of(headers: &HeaderMap) -> Option<String> {
    headers
        .get(CONNECTION_ID_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

fn unauthorized() -> (StatusCode, Json<Value>) {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "error": "Unauthorized", "message": "invalid credential" })),
    )
}

fn stale_write() -> (StatusCode, Json<Value>) {
    (
        StatusCode::CONFLICT,
        Json(json!({ "error": "StaleWrite", "message": "superseded connection" })),
    )
}

/// Reject a write that does not carry the Worker's current connection token.
fn connection_ok(state: &HubState, headers: &HeaderMap) -> bool {
    connection_of(headers).as_deref() == Some(state.current_connection.lock().unwrap().as_str())
}

async fn ws_handler(
    upgrade: WebSocketUpgrade,
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Response {
    let _ = state.authorized.send(bearer_ok(&headers));
    upgrade.on_upgrade(move |socket| pump(socket, state))
}

async fn pump(socket: WebSocket, state: HubState) {
    let (mut sink, mut source) = socket.split();
    let mut outbound = state.outbound.lock().await;
    loop {
        tokio::select! {
            incoming = source.next() => match incoming {
                Some(Ok(Message::Text(text))) => {
                    if let Ok(value) = serde_json::from_str::<Value>(&text) {
                        let _ = state.frames.send(value);
                    }
                }
                Some(Ok(_)) => {}
                Some(Err(_)) | None => break,
            },
            outgoing = outbound.recv() => {
                let Some(value) = outgoing else { break };
                let Ok(text) = serde_json::to_string(&value) else { break };
                if sink.send(Message::Text(text)).await.is_err() {
                    break;
                }
            }
        }
    }
}

async fn progress(
    State(state): State<HubState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<ProgressReportRequest>,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    let receipt = ProgressReceipt {
        task_id: TaskId::new(task_id.clone()),
        accepted_at_ms: 2,
        first_accepted_at_ms: 1,
        duplicate: false,
    };
    let _ = state.reports.send(Report::Progress {
        task_id,
        connection_id: connection_of(&headers),
        report: body.report,
    });
    if let Some(gate) = &state.progress_gate {
        gate.notified().await;
    }
    // Observe before failing, so the test sees the attempt and a replay can recover it.
    if state
        .progress_failures
        .try_update(Ordering::SeqCst, Ordering::SeqCst, |remaining| {
            remaining.checked_sub(1)
        })
        .is_ok()
    {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "Unavailable", "message": "progress ack lost" })),
        );
    }
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("progress receipt json")),
    )
}

async fn finish(
    State(state): State<HubState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    Json(_body): Json<FinishReportRequest>,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    let _ = state.reports.send(Report::Finish {
        task_id: task_id.clone(),
        connection_id: connection_of(&headers),
    });
    if state.finish_fails {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "Unavailable", "message": "finish blocked for test" })),
        );
    }
    let receipt = FinishReceipt {
        task_id: TaskId::new(task_id.clone()),
        task_status: TaskStatus::Finished,
        changed: true,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("finish receipt json")),
    )
}

async fn activity(
    State(state): State<HubState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    let body_bytes = body.len();
    let attempt = state.activity_attempts.fetch_add(1, Ordering::SeqCst) + 1;
    let forced = state
        .activity_fail_at
        .filter(|(at, _)| *at == attempt)
        .map(|(_, status)| status);
    let within_limit = body_bytes <= MAX_BODY_BYTES;
    let accepted = within_limit && !matches!(forced, Some(StatusCode::PAYLOAD_TOO_LARGE));
    if let Ok(request) = serde_json::from_slice::<ActivityUploadRequest>(&body) {
        let _ = state.reports.send(Report::Activity {
            task_id: task_id.clone(),
            connection_id: connection_of(&headers),
            items: request.items,
            run: request.run,
            summary: request.summary,
            body_bytes,
            accepted,
        });
    }
    if !within_limit {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({ "error": "PayloadTooLarge", "message": "request body too large" })),
        );
    }
    if let Some(status) = forced {
        return (
            status,
            Json(json!({ "error": "Unavailable", "message": "activity ack lost for test" })),
        );
    }
    let receipt = ActivityUploadReceipt {
        task_id: TaskId::new(task_id.clone()),
        stored: accepted as u64,
        changed: true,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("activity receipt json")),
    )
}

/// Accept one compressed archive chunk, appending a contiguous prefix.
async fn archive_chunks(
    State(state): State<HubState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<ArchiveChunkRequest>,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    state.archive_attempts.fetch_add(1, Ordering::SeqCst);
    if state.archive_fails.load(Ordering::SeqCst) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "Unavailable", "message": "archive interrupted for test" })),
        );
    }
    if let Some(archive) = &state.initial_archive {
        // A confirmed archive is immutable; the Hub ignores further chunks but reports the
        // confirmed state so the Worker still has to finalize against its own local facts.
        let receipt = ArchiveChunkReceipt {
            task_id: TaskId::new(task_id),
            received_bytes: archive.compressed.len() as u64,
            confirmed: true,
        };
        return (
            StatusCode::OK,
            Json(serde_json::to_value(receipt).expect("archive chunk receipt json")),
        );
    }
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(body.data_base64.as_bytes())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "InvalidInput", "message": "chunk is not base64" })),
        );
    };
    let received_bytes = {
        let mut archives = state.archives.lock().unwrap();
        let entry = archives.entry(task_id.clone()).or_default();
        let offset = usize::try_from(body.offset).unwrap_or(usize::MAX);
        let prefix_matches = offset >= entry.len() || {
            let overlap = entry.len().min(offset.saturating_add(bytes.len())) - offset;
            entry[offset..offset + overlap] == bytes[..overlap]
        };
        if offset == 0 && !entry.is_empty() && !prefix_matches {
            // Mirror the Hub: an offset-zero chunk replaces a conflicting unconfirmed prefix.
            *entry = bytes;
        } else if offset == entry.len() {
            entry.extend_from_slice(&bytes);
        } else if offset < entry.len() {
            let end = offset.saturating_add(bytes.len()).min(entry.len());
            if entry[offset..end] != bytes[..end - offset] {
                return (
                    StatusCode::CONFLICT,
                    Json(json!({ "error": "ArchiveConflict", "message": "chunk conflicts" })),
                );
            }
            if offset + bytes.len() > entry.len() {
                entry.extend_from_slice(&bytes[entry.len() - offset..]);
            }
        } else {
            return (
                StatusCode::CONFLICT,
                Json(json!({ "error": "ArchiveOffsetGap", "message": "chunk gap" })),
            );
        }
        entry.len() as u64
    };
    let receipt = ArchiveChunkReceipt {
        task_id: TaskId::new(task_id),
        received_bytes,
        confirmed: false,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("archive chunk receipt json")),
    )
}

/// Confirm the accumulated archive and surface its bytes to the test.
async fn archive_finalize(
    State(state): State<HubState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<ArchiveFinalizeRequest>,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    if state.archive_fails.load(Ordering::SeqCst) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "Unavailable", "message": "archive interrupted for test" })),
        );
    }
    if let Some(archive) = &state.initial_archive {
        let _ = state.reports.send(Report::Archive {
            task_id: task_id.clone(),
            compressed: archive.compressed.clone(),
            raw_length: body.raw_length,
            raw_sha256: body.raw_sha256.clone(),
        });
        if body.raw_length == archive.raw_length && body.raw_sha256 == archive.raw_sha256 {
            let receipt = ArchiveFinalizeReceipt {
                task_id: TaskId::new(task_id),
                confirmed: true,
            };
            return (
                StatusCode::OK,
                Json(serde_json::to_value(receipt).expect("archive finalize receipt json")),
            );
        }
        return (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "ArchiveConflict",
                "message": "the confirmed archive differs from the local stdout"
            })),
        );
    }
    let compressed = state
        .archives
        .lock()
        .unwrap()
        .get(&task_id)
        .cloned()
        .unwrap_or_default();
    let _ = state.reports.send(Report::Archive {
        task_id: task_id.clone(),
        compressed,
        raw_length: body.raw_length,
        raw_sha256: body.raw_sha256.clone(),
    });
    let receipt = ArchiveFinalizeReceipt {
        task_id: TaskId::new(task_id),
        confirmed: true,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("archive finalize receipt json")),
    )
}

/// The stub response for a Deliverable write under the active mode.
fn deliverable_rejection(mode: DeliverableMode, code: &str) -> Option<(StatusCode, Json<Value>)> {
    match mode {
        DeliverableMode::Success => None,
        DeliverableMode::Transient => Some((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "Unavailable",
                "message": "deliverable write interrupted for test"
            })),
        )),
        DeliverableMode::Reject => Some((
            StatusCode::CONFLICT,
            Json(json!({ "error": code, "message": "stub rejection" })),
        )),
    }
}

async fn artifact_put(
    State(state): State<HubState>,
    Path((task_id, artifact_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<ArtifactRegistrationRequest>,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    if let Some(rejection) = deliverable_rejection(state.deliverable_mode, "ArtifactConflict") {
        return rejection;
    }
    state
        .deliverable_artifacts
        .lock()
        .unwrap()
        .insert(artifact_id.clone(), (body.size_bytes, 0));
    let receipt = ArtifactUploadReceipt {
        task_id: TaskId::new(task_id),
        artifact_id,
        received_bytes: 0,
        confirmed: false,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("artifact receipt json")),
    )
}

async fn artifact_chunk(
    State(state): State<HubState>,
    Path((task_id, artifact_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<ArtifactChunkRequest>,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    if let Some(rejection) = deliverable_rejection(state.deliverable_mode, "ArtifactConflict") {
        return rejection;
    }
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(body.data_base64.as_bytes())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "InvalidInput", "message": "chunk is not base64" })),
        );
    };
    let received_bytes = {
        let mut artifacts = state.deliverable_artifacts.lock().unwrap();
        let entry = artifacts.entry(artifact_id.clone()).or_insert((0, 0));
        entry.1 = body.offset.saturating_add(bytes.len() as u64);
        entry.1
    };
    let receipt = ArtifactUploadReceipt {
        task_id: TaskId::new(task_id),
        artifact_id,
        received_bytes,
        confirmed: false,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("artifact chunk receipt json")),
    )
}

async fn artifact_finalize(
    State(state): State<HubState>,
    Path((task_id, artifact_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    if let Some(rejection) =
        deliverable_rejection(state.deliverable_mode, "ArtifactVerificationFailed")
    {
        return rejection;
    }
    let size_bytes = state
        .deliverable_artifacts
        .lock()
        .unwrap()
        .get(&artifact_id)
        .map_or(0, |(size, _)| *size);
    let receipt = ArtifactUploadReceipt {
        task_id: TaskId::new(task_id),
        artifact_id,
        received_bytes: size_bytes,
        confirmed: true,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("artifact finalize receipt json")),
    )
}

async fn artifact_delete(
    State(state): State<HubState>,
    Path((_task_id, artifact_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    if let Some(rejection) = deliverable_rejection(state.deliverable_mode, "ArtifactConflict") {
        return rejection;
    }
    state
        .deliverable_artifacts
        .lock()
        .unwrap()
        .remove(&artifact_id);
    (StatusCode::NO_CONTENT, Json(Value::Null))
}

async fn link_put(
    State(state): State<HubState>,
    Path((task_id, link_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(_body): Json<LinkRegistrationRequest>,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    if let Some(rejection) = deliverable_rejection(state.deliverable_mode, "LinkConflict") {
        return rejection;
    }
    let receipt = LinkRegistrationReceipt {
        task_id: TaskId::new(task_id),
        link_id,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("link receipt json")),
    )
}

async fn link_delete(
    State(state): State<HubState>,
    Path((_task_id, _link_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    if let Some(rejection) = deliverable_rejection(state.deliverable_mode, "LinkConflict") {
        return rejection;
    }
    (StatusCode::NO_CONTENT, Json(Value::Null))
}

async fn result(
    State(state): State<HubState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<ResultReportRequest>,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    let digest = body.text.as_deref().map(myrlet_protocol::result_sha256);
    let duplicate = {
        let mut stored = state.result_sha.lock().unwrap();
        let duplicate = *stored == digest;
        if !duplicate {
            *stored = digest.clone();
        }
        duplicate
    };
    let receipt = ResultReceipt {
        task_id: TaskId::new(task_id.clone()),
        recorded_at_ms: body.text.as_ref().map(|_| 3),
        result_sha256: digest,
        cleared: body.text.is_none(),
        duplicate,
    };
    let hold = body.text.as_deref() == Some("A");
    let _ = state.reports.send(Report::Result {
        task_id,
        connection_id: connection_of(&headers),
        observed_at_ms: body.observed_at_ms,
        text: body.text,
        duplicate,
    });
    if hold {
        if let Some((gate, status)) = &state.result_gate {
            // Gate only the first "A"; a retry after reconnect must not block again.
            if !state.result_gate_used.swap(true, Ordering::SeqCst) {
                gate.notified().await;
                if !status.is_success() {
                    return (*status, Json(json!({ "error": "RequestTimeout" })));
                }
            }
        }
    }
    if state.malformed_result_reply {
        return (StatusCode::OK, Json(json!("not a Result receipt")));
    }
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("result receipt json")),
    )
}

/// The snapshot the stub Hub answers a claim with, or the empty default.
async fn claim_snapshot(state: &HubState) -> myrlet_protocol::ClaimContextSnapshot {
    state
        .claim_fixture
        .lock()
        .await
        .as_ref()
        .map(ClaimFixture::snapshot)
        .unwrap_or_else(empty_context)
}

/// `POST /v1/workers/claim`: commit one Task for the named Slot.
async fn claim(
    State(state): State<HubState>,
    headers: HeaderMap,
    Json(body): Json<ClaimTaskRequest>,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    let connection_id = connection_of(&headers);
    let _ = state.reports.send(Report::Claim {
        task_id: body.task_id.to_string(),
        slot_id: body.slot_id.to_string(),
        connection_id: connection_id.clone(),
    });
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    if state.claim_refused {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "error": "AlreadyClaimed", "message": "another worker holds it" })),
        );
    }
    if state.oversize_first_claim.swap(false, Ordering::SeqCst) {
        return (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "ContextSnapshotTooLarge",
                "message": "the resolved context snapshot is 200000 bytes, exceeding the 196608 byte limit"
            })),
        );
    }
    let losing = std::mem::take(&mut *state.lose_first_claim_reply.lock().await);
    if state.mismatch_first_claim.swap(false, Ordering::SeqCst) {
        // The Hub commits the requested Task but answers with a different one. The Worker
        // must keep the pending claim and replay it rather than strand it in `Attempting`.
        let committed = stub_task(&body.task_id, &body.slot_id, state.executor_kind);
        *state.committed.lock().await = Some(committed);
        let mismatched = stub_task(
            &TaskId::new("task_mismatched_reply"),
            &body.slot_id,
            state.executor_kind,
        );
        return (
            StatusCode::OK,
            Json(
                serde_json::to_value(ClaimTaskResponse {
                    task: mismatched,
                    context: claim_snapshot(&state).await,
                    session_reuse: None,
                })
                .expect("claim response json"),
            ),
        );
    }
    // Replaying the same claim after a lost reply returns the committed Task.
    if let Some(committed) = state.committed.lock().await.clone() {
        if committed.id == body.task_id && committed.slot_id.as_ref() == Some(&body.slot_id) {
            let response = ClaimTaskResponse {
                task: committed,
                context: claim_snapshot(&state).await,
                session_reuse: None,
            };
            return (
                StatusCode::OK,
                Json(serde_json::to_value(response).expect("claim response json")),
            );
        }
        return (
            StatusCode::CONFLICT,
            Json(json!({ "error": "AlreadyClaimed", "message": "already committed" })),
        );
    }
    let mut task = stub_task(&body.task_id, &body.slot_id, state.executor_kind);
    if let Some(fixture) = state.claim_fixture.lock().await.as_ref() {
        fixture.apply(&mut task);
    }
    let gate_this_claim = !losing && state.claim_held.load(Ordering::SeqCst);
    if gate_this_claim {
        if let Some(gate) = &state.claim_gate {
            gate.notified().await;
        }
    }
    if losing {
        *state.committed.lock().await = Some(task.clone());
        // Committed at the Hub, but the acknowledgement is lost in transit.
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "InternalError", "message": "reply lost" })),
        );
    }
    (
        StatusCode::OK,
        Json(
            serde_json::to_value(ClaimTaskResponse {
                task,
                context: claim_snapshot(&state).await,
                session_reuse: state.session_reuse.clone(),
            })
            .expect("claim response json"),
        ),
    )
}

/// `GET /v1/worker/tasks/{id}/result`: the current Hub copy for a comparison.
async fn read_result(
    State(state): State<HubState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    let _ = state.reports.send(Report::ReadResult {
        task_id: task_id.clone(),
    });
    let view = WorkerResultView {
        task_id: TaskId::new(task_id),
        text: None,
        recorded_at_ms: None,
        result_sha256: None,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(view).expect("result view json")),
    )
}

/// `GET /v1/tasks/{id}`: the Worker-scoped Task read carrying the Hub's archive stamp.
async fn task_read(
    State(state): State<HubState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    let archived_at_ms = state.archived_at_ms.lock().unwrap().get(&task_id).copied();
    let mut task = state.committed.lock().await.clone().unwrap_or_else(|| {
        stub_task(
            &TaskId::new(&task_id),
            &SlotId::new("slot-1"),
            myrlet_protocol::ExecutorKind::Process,
        )
    });
    task.archived_at_ms = archived_at_ms;
    let response = myrlet_protocol::TaskReadResponse::Full {
        task,
        related: Vec::new(),
        related_truncated: false,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(response).expect("task read json")),
    )
}

fn stub_task(
    task_id: &TaskId,
    slot_id: &SlotId,
    executor_kind: myrlet_protocol::ExecutorKind,
) -> TaskRecord {
    let definition: myrlet_protocol::TaskDefinition = serde_json::from_value(json!({
        "title": "Stub task",
        "prompt": "Write progress, then stop.",
    }))
    .expect("task definition");
    TaskRecord {
        id: task_id.clone(),
        root_task_id: task_id.clone(),
        depth: 1,
        status: TaskStatus::Dispatched,
        owner_worker_id: None,
        created_at_ms: 1,
        updated_at_ms: 1,
        terminal_at_ms: Some(1),
        archived_at_ms: None,
        finished_at_ms: None,
        task: definition,
        blocked_by: Vec::new(),
        claimed_worker_id: Some(WorkerId::new(WORKER_ID)),
        slot_id: Some(slot_id.clone()),
        executor_kind: Some(executor_kind),
        claimed_at_ms: Some(2),
        cancel_state: None,
        cancel_reason: None,
        deliverable: Default::default(),
        progress: None,
        activity_count: 0,
        run: None,
        subtree: Default::default(),
    }
}

/// A one-step Progress report at a fixed stamp, for direct reporter assertions.
pub fn progress_report(
    observed_at_ms: i64,
    index: u32,
    title: &str,
    estimate_min: u32,
) -> ProgressReportRequest {
    ProgressReportRequest {
        observed_at_ms,
        report: ProgressFileDocument {
            progress: vec![myrlet_protocol::ProgressStep {
                index,
                title: title.to_owned(),
                status: myrlet_protocol::StepStatus::Running,
                detail: None,
                estimate_min,
                started_at_ms: None,
                ended_at_ms: None,
            }],
        },
    }
}

/// One Hub control frame with the canonical envelope (no epoch, no connection id).
pub fn hub_frame(kind: &str, payload: Value) -> Value {
    json!({
        "v": WORKER_PROTOCOL_VERSION,
        "kind": kind,
        "messageId": format!("msg_{}", uuid::Uuid::new_v4().simple()),
        "workerId": WORKER_ID,
        "sentAtMs": 1,
        "payload": payload,
    })
}

/// `hub.welcome` carrying the stub's `connectionId` and timings.
pub fn welcome_frame() -> Value {
    welcome_frame_with(CONNECTION_ID, 5_000, 20_000)
}

/// `hub.welcome` with an explicit connection token and timings.
pub fn welcome_frame_with(
    connection_id: &str,
    heartbeat_interval_ms: u64,
    lease_ttl_ms: u64,
) -> Value {
    hub_frame(
        "hub.welcome",
        json!({
            "hubId": "hub_stub",
            "workerId": WORKER_ID,
            "connectionId": connection_id,
            "heartbeatIntervalMs": heartbeat_interval_ms,
            "leaseTtlMs": lease_ttl_ms,
        }),
    )
}

/// A `hub.welcome` that names a different Hub, so the Worker must disconnect.
pub fn wrong_hub_welcome() -> Value {
    hub_frame(
        "hub.welcome",
        json!({
            "hubId": "hub_other",
            "workerId": WORKER_ID,
            "connectionId": CONNECTION_ID,
            "heartbeatIntervalMs": 5_000,
            "leaseTtlMs": 20_000,
        }),
    )
}

/// `task.cancelled_ack` for one Task.
pub fn cancelled_ack(task_id: &str, recorded: bool) -> Value {
    hub_frame(
        "task.cancelled_ack",
        json!({ "taskId": task_id, "recorded": recorded }),
    )
}

/// `hub.wakeup`: one queued Task the Worker may claim.
pub fn wakeup_frame(task_id: &str) -> Value {
    hub_frame("hub.wakeup", json!({ "taskId": task_id }))
}

/// Credential document matching [`WORKER_ID`], [`CREDENTIAL`], and the stub's Hub ID.
pub fn credentials() -> WorkerCredentials {
    WorkerCredentials {
        hub_id: "hub_stub".to_owned(),
        worker_id: WorkerId::new(WORKER_ID),
        credential: CREDENTIAL.to_owned(),
    }
}

/// Flat `worker.yaml` with `slots` Slots and the given `process` Executors.
pub fn process_yaml(hub_url: &str, slots: u16, executors: &[&str]) -> String {
    let mut yaml = format!("hub: {hub_url}\nslots: {slots}\nexecutors:\n");
    for script in executors {
        let script = format!("'{}'", script.replace('\'', "''"));
        yaml.push_str(&format!(
            "  - kind: process\n    path: /bin/sh\n    args: [\"-c\", {script}]\n"
        ));
    }
    yaml
}

/// Flat `worker.yaml` with a single `claude` Executor whose `path` is `program`.
pub fn claude_yaml(hub_url: &str, slots: u16, program: &str) -> String {
    format!("hub: {hub_url}\nslots: {slots}\nexecutors:\n  - kind: claude\n    path: {program}\n")
}

/// The Task directory path for one Task inside a Home.
/// Read the durable per-Task record the Worker wrote to `tasks/<id>/task.json`.
pub fn stored_record(
    home: &myrlet_protocol::MyrletHome,
    task_id: &str,
) -> Option<myrlet_worker::LocalTaskRecord> {
    TaskStore::open(home.worker_tasks_dir())
        .ok()
        .and_then(|store| store.get(&myrlet_protocol::TaskId::new(task_id)))
}

/// Occupied Slots as recorded in the durable per-Task `task.json` files.
pub fn occupied_slots(home: &myrlet_protocol::MyrletHome) -> Vec<SlotId> {
    TaskStore::open(home.worker_tasks_dir())
        .map(|store| store.occupied_slots())
        .unwrap_or_default()
}

/// Number of Task records retained in the durable store.
pub fn retained_task_count(home: &myrlet_protocol::MyrletHome) -> usize {
    TaskStore::open(home.worker_tasks_dir())
        .map(|store| store.len())
        .unwrap_or_default()
}

/// Allow more than the Worker's default 30 s `shutdownTimeoutMs` drain bound so a test fails
/// on a drain that never returns rather than on ordinary process-group cleanup.
const SHUTDOWN_BOUND: Duration = Duration::from_secs(35);

/// Wait for the Worker runtime task to exit cleanly after `shutdown` is signalled.
///
/// Each failure mode is asserted separately so a shutdown regression cannot pass silently:
/// the runtime must exit within the product's drain bound, the task must join, and `run()`
/// must return `Ok`. Tests that own a live Harness therefore wait out the configured drain
/// instead of detaching the runtime.
pub async fn stop_worker(
    worker: tokio::task::JoinHandle<Result<(), myrlet_worker_daemon::RuntimeError>>,
    shutdown: tokio::sync::watch::Sender<bool>,
) {
    shutdown.send(true).expect("signal shutdown");
    let joined = tokio::time::timeout(SHUTDOWN_BOUND, worker)
        .await
        .expect("worker runtime exited within its shutdown bound")
        .expect("worker runtime task joined");
    joined.expect("worker runtime returned Ok");
}
