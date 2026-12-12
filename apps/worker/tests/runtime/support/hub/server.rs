//! The stub Hub server: scenario options, the writes it records, and the one serialized
//! launch path. Route handlers live in the sibling modules.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::Router;
use serde_json::Value;
use tokio::net::TcpListener;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::sync::Mutex;

use protocol::{ActivityItem, ExecutorKind, ProgressFileDocument, RunRecord, TaskRecord};

use super::archive::{archive_chunks, archive_finalize, ConfirmedArchive};
use super::auth::initial_connection;
use super::claim::{claim, ClaimFixture};
use super::deliverable::{
    artifact_chunk, artifact_delete, artifact_finalize, artifact_put, link_delete, link_put,
};
use super::frames::{hub_frame, welcome_frame, welcome_frame_with};
use super::handlers::{activity, finish, metrics, progress, read_result, result, task_read};
use super::ws::ws_handler;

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
    /// One `POST /v1/worker/metrics` batch, with the sequences it carried.
    Metrics { samples: Vec<u64> },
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
pub(super) struct HubState {
    pub(super) reports: UnboundedSender<Report>,
    pub(super) frames: UnboundedSender<Value>,
    /// Each inbound `task.cancel` frame, announced once it has been written to the socket.
    pub(super) cancel_sent: UnboundedSender<String>,
    pub(super) outbound: Arc<Mutex<UnboundedReceiver<Value>>>,
    pub(super) authorized: UnboundedSender<bool>,
    /// The one live connection token; a write with any other value is `409 StaleWrite`.
    pub(super) current_connection: Arc<std::sync::Mutex<String>>,
    pub(super) result_gate: Option<(Arc<tokio::sync::Notify>, StatusCode)>,
    /// The first gated Result write has already consumed the gate.
    pub(super) result_gate_used: Arc<AtomicBool>,
    /// Hold a successful Progress response after its report has been observed.
    pub(super) progress_gate: Option<Arc<tokio::sync::Notify>>,
    /// Hold a successful metrics response after its batch has been observed.
    pub(super) metrics_gate: Option<Arc<tokio::sync::Notify>>,
    /// The one metrics response the gate holds has already been consumed.
    pub(super) metrics_gate_used: Arc<AtomicBool>,
    /// Answer each `worker.heartbeat` with `hub.heartbeat_ack`. A short-lease scenario needs
    /// inbound frames to keep the Worker session inside its TTL.
    pub(super) ack_heartbeats: bool,
    /// Gate only the first Progress request; later reports answer immediately so a fallback
    /// poll cannot silently take the hold meant for one explicit `progress sync`.
    pub(super) progress_gate_once: bool,
    pub(super) progress_gate_used: Arc<AtomicBool>,
    /// Truncate the first claim acknowledgement after committing the Task.
    pub(super) lose_first_claim_reply: Arc<Mutex<bool>>,
    /// Commit the first claim but answer with a different Task ID (a mismatched reply).
    pub(super) mismatch_first_claim: Arc<AtomicBool>,
    /// Refuse the first claim with `409 ContextSnapshotTooLarge`, committing nothing.
    pub(super) oversize_first_claim: Arc<AtomicBool>,
    /// The committed Task, replayed to the owning Worker on a repeated claim.
    pub(super) committed: Arc<Mutex<Option<TaskRecord>>>,
    /// Hold one successful claim response until `claim_held` is cleared.
    pub(super) claim_gate: Option<Arc<tokio::sync::Notify>>,
    pub(super) claim_held: Arc<AtomicBool>,
    /// Refuse every claim as if another Worker already held the Task.
    pub(super) claim_refused: bool,
    /// Fail every `/finish`, so only a cancellation ACK can end handling.
    pub(super) finish_fails: bool,
    /// The claim-captured Prompts and definition the stub answers every claim with.
    pub(super) claim_fixture: Arc<Mutex<Option<ClaimFixture>>>,
    /// The Executor kind the Hub resolves for a claim.
    pub(super) executor_kind: ExecutorKind,
    /// Return a server error for the first N Progress writes (a lost acknowledgement).
    pub(super) progress_failures: Arc<AtomicUsize>,
    /// Reject or ambiguously fail the Nth Activity request (1-based attempt index).
    pub(super) activity_fail_at: Option<(usize, StatusCode)>,
    pub(super) activity_attempts: Arc<AtomicUsize>,
    /// The digest the stub currently stores as the Task's Result.
    pub(super) result_sha: Arc<std::sync::Mutex<Option<String>>>,
    /// Answer a Result write with `200` and a body that is not a Result receipt.
    pub(super) malformed_result_reply: bool,
    /// Compressed archive chunks received per Task, assembled on finalization.
    pub(super) archives: Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>>,
    /// An archive the Hub has already confirmed and therefore never accepts new bytes for.
    pub(super) initial_archive: Option<Arc<ConfirmedArchive>>,
    /// Refuse every archive chunk/finalize request, modelling an interrupted transfer.
    pub(super) archive_fails: Arc<AtomicBool>,
    /// Number of archive chunk requests observed, so a test can wait for an attempt.
    pub(super) archive_attempts: Arc<AtomicUsize>,
    /// Hub-authoritative archive stamps returned by `GET /v1/tasks/{id}`.
    pub(super) archived_at_ms: Arc<std::sync::Mutex<std::collections::HashMap<String, i64>>>,
    /// How Deliverable Artifact/Link writes are answered.
    pub(super) deliverable_mode: DeliverableMode,
    /// Confirm an Artifact on registration without requiring any chunk.
    pub(super) confirm_artifacts_on_put: bool,
    /// Declared size and acknowledged prefix per stub Artifact.
    pub(super) deliverable_artifacts:
        Arc<std::sync::Mutex<std::collections::HashMap<String, (u64, u64)>>>,
    /// Tear the current Worker socket down without stopping the stub Hub.
    pub(super) disconnect: tokio::sync::broadcast::Sender<()>,
}

/// A running stub Hub with channels for observing and driving one Worker.
pub struct StubHub {
    pub url: String,
    reports: UnboundedReceiver<Report>,
    frames: UnboundedReceiver<Value>,
    cancel_sent: UnboundedReceiver<String>,
    outbound: UnboundedSender<Value>,
    authorized: UnboundedReceiver<bool>,
    claim_gate: Option<Arc<tokio::sync::Notify>>,
    claim_held: Arc<AtomicBool>,
    current_connection: Arc<std::sync::Mutex<String>>,
    archive_fails: Arc<AtomicBool>,
    archive_attempts: Arc<AtomicUsize>,
    /// Hub-authoritative archive stamps returned to the Worker's Task read.
    archived_at_ms: Arc<std::sync::Mutex<std::collections::HashMap<String, i64>>>,
    /// Tear down the current Worker socket without stopping the stub Hub.
    disconnect: tokio::sync::broadcast::Sender<()>,
    /// Keep at most a small number of stub-Hub scenarios alive at once. The suite spawns many
    /// real Worker runtimes and processes; without a cap, a highly parallel test runner starves
    /// them and unrelated report/claim waits time out.
    _serial: tokio::sync::OwnedSemaphorePermit,
}

impl StubHub {
    /// Drop the Worker's current WSS connection while the stub Hub keeps serving, so the
    /// Worker reconnects as it would after a temporary Hub or network disconnect.
    pub fn disconnect_worker(&self) {
        let _ = self.disconnect.send(());
    }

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

    /// Wait until a `task.cancel` frame for `task_id` has been written to the Worker's socket.
    ///
    /// This proves only that the frame left the Hub; it does **not** prove the Worker entered
    /// its cancel handler, which runs asynchronously after the socket read. A test can then
    /// assert that the Worker keeps framing fresh heartbeats while no cancel answer arrives,
    /// which shows the session stayed alive without claiming handler entry.
    pub async fn await_cancel_sent(&mut self, task_id: &str) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let sent = tokio::time::timeout(remaining, self.cancel_sent.recv())
                .await
                .expect("the cancel frame was never written to the Worker")
                .expect("cancel channel closed");
            if sent == task_id {
                return;
            }
        }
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
            serde_json::json!({ "taskId": task_id, "reason": "test cancel" }),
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

#[derive(Default)]
pub(super) struct Options {
    pub(super) claim_fixture: Option<ClaimFixture>,
    pub(super) stale_first_connection: bool,
    pub(super) result_gate: Option<(Arc<tokio::sync::Notify>, StatusCode)>,
    pub(super) progress_gate: Option<Arc<tokio::sync::Notify>>,
    pub(super) progress_gate_once: bool,
    /// Hold the first metrics response after its batch has been observed.
    pub(super) metrics_gate: Option<Arc<tokio::sync::Notify>>,
    /// Acknowledge Worker heartbeats so a short-lease scenario keeps its session.
    pub(super) ack_heartbeats: bool,
    pub(super) lose_first_claim_reply: bool,
    pub(super) mismatch_first_claim: bool,
    pub(super) oversize_first_claim: bool,
    pub(super) claim_gate: Option<Arc<tokio::sync::Notify>>,
    pub(super) claim_refused: bool,
    pub(super) finish_fails: bool,
    pub(super) executor_kind: Option<ExecutorKind>,
    pub(super) progress_failures: usize,
    pub(super) activity_fail_at: Option<(usize, StatusCode)>,
    /// A Result the stub already holds, so a replay is answered as a duplicate.
    pub(super) initial_result: Option<String>,
    /// Answer a Result write with `200` and a body that is not a Result receipt.
    pub(super) malformed_result_reply: bool,
    /// Refuse archive chunk/finalize requests.
    pub(super) archive_fails: bool,
    /// An archive the Hub has already confirmed, with the facts it was confirmed under.
    pub(super) initial_archive: Option<ConfirmedArchive>,
    /// How Deliverable Artifact/Link writes are answered.
    pub(super) deliverable_mode: DeliverableMode,
    /// Confirm an Artifact on registration without requiring any chunk, as a Hub that already
    /// holds the verified bytes would.
    pub(super) confirm_artifacts_on_put: bool,
}

pub(super) async fn launch(options: Options) -> StubHub {
    static SERIAL: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> = std::sync::OnceLock::new();
    let serial = Arc::clone(SERIAL.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(2))))
        .acquire_owned()
        .await
        .expect("stub-Hub test slot");
    let (disconnect_tx, _) = tokio::sync::broadcast::channel(4);
    let (reports_tx, reports) = mpsc::unbounded_channel();
    let (frames_tx, frames) = mpsc::unbounded_channel();
    let (cancel_tx, cancel_sent) = mpsc::unbounded_channel();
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
        cancel_sent: cancel_tx,
        outbound: Arc::new(Mutex::new(outbound)),
        authorized: authorized_tx,
        current_connection: Arc::clone(&current_connection),
        result_gate: options.result_gate,
        result_gate_used: Arc::new(AtomicBool::new(false)),
        progress_gate: options.progress_gate,
        metrics_gate: options.metrics_gate,
        metrics_gate_used: Arc::new(AtomicBool::new(false)),
        ack_heartbeats: options.ack_heartbeats,
        progress_gate_once: options.progress_gate_once,
        progress_gate_used: Arc::new(AtomicBool::new(false)),
        lose_first_claim_reply: Arc::new(Mutex::new(options.lose_first_claim_reply)),
        mismatch_first_claim: Arc::new(AtomicBool::new(options.mismatch_first_claim)),
        oversize_first_claim: Arc::new(AtomicBool::new(options.oversize_first_claim)),
        committed: Arc::default(),
        claim_gate: options.claim_gate.clone(),
        claim_held: Arc::clone(&claim_held),
        claim_refused: options.claim_refused,
        finish_fails: options.finish_fails,
        claim_fixture: Arc::new(Mutex::new(options.claim_fixture)),
        executor_kind: options.executor_kind.unwrap_or(ExecutorKind::Process),
        progress_failures: Arc::new(AtomicUsize::new(options.progress_failures)),
        activity_fail_at: options.activity_fail_at,
        activity_attempts: Arc::new(AtomicUsize::new(0)),
        result_sha: Arc::new(std::sync::Mutex::new(
            options
                .initial_result
                .as_deref()
                .map(protocol::result_sha256),
        )),
        malformed_result_reply: options.malformed_result_reply,
        archives: Arc::default(),
        initial_archive: options.initial_archive.map(Arc::new),
        archive_fails: Arc::clone(&archive_fails),
        disconnect: disconnect_tx.clone(),
        archive_attempts: Arc::clone(&archive_attempts),
        archived_at_ms: Arc::clone(&archived_at_ms),
        deliverable_mode: options.deliverable_mode,
        confirm_artifacts_on_put: options.confirm_artifacts_on_put,
        deliverable_artifacts: Arc::default(),
    };
    let router = Router::new()
        .route("/v1/workers/connect", get(ws_handler))
        .route("/v1/workers/claim", post(claim))
        .route("/v1/worker/metrics", post(metrics))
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
        cancel_sent,
        outbound: outbound_tx,
        authorized,
        claim_gate: options.claim_gate,
        claim_held,
        current_connection,
        archive_fails,
        archive_attempts,
        archived_at_ms,
        disconnect: disconnect_tx,
        _serial: serial,
    }
}
