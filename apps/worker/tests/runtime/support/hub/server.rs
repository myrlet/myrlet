//! The stub Hub server: scenario options, the writes it records, and the one serialized
//! launch path. Route handlers live in the sibling modules.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::SocketAddr;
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
use tokio::task::JoinHandle;

use protocol::{
    ActivityItem, ArtifactRegistrationRequest, ExecutorKind, LifecycleEvent, LifecycleReport,
    ProgressFileDocument, RunRecord, TaskRecord,
};

use super::archive::{archive_put, ConfirmedArchive};
use super::auth::initial_connection;
use super::claim::{claim, ClaimFixture};
use super::deliverable::{artifact_delete, artifact_put, link_delete, link_put};
use super::frames::{hub_frame, welcome_frame, welcome_frame_with};
use super::handlers::{
    activity, lifecycle, progress, read_result, result, round_result, task_read,
};
use super::ws::ws_handler;

/// One HTTP write the Worker posted to the stub Hub.
#[derive(Debug, Clone, PartialEq)]
pub enum Report {
    Progress {
        task_id: String,
        connection_id: Option<String>,
        report: ProgressFileDocument,
    },
    /// One ordered lifecycle report accepted by the stub.
    Lifecycle {
        task_id: String,
        connection_id: Option<String>,
        seq: u64,
        observed_at_ms: i64,
        event: LifecycleEvent,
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
        /// Encoded request-body length, so a test can assert the upload stayed within bounds.
        body_bytes: usize,
        /// The stub accepted (stored) the batch; a rejected oversized request is `false`.
        accepted: bool,
    },
    /// One `/v1/worker/claim` attempt, whether it won or lost.
    Claim {
        task_id: String,
        slot_id: String,
        connection_id: Option<String>,
    },
    /// One `GET .../result` comparison read.
    ReadResult { task_id: String },
    /// One Round Result / Usage / tool-metric report.
    RoundResult {
        task_id: String,
        text: Option<String>,
        usage: bool,
        tool_duration_ms: Option<u64>,
        tool_call_count: Option<u64>,
        tool_error_count: Option<u64>,
    },
    /// One confirmed compressed stdout archive, with the declared uncompressed facts.
    Archive {
        task_id: String,
        compressed: Vec<u8>,
        raw_length: u64,
        raw_sha256: String,
    },
}

/// One Activity batch committed by the stub Hub, with the receipt facts it returned.
#[derive(Debug, Clone, PartialEq)]
pub struct ActivityCommit {
    pub task_id: String,
    pub stored: u64,
    pub changed: bool,
}

/// One lifecycle request observed by the stub Hub.
#[derive(Debug, Clone, PartialEq)]
pub struct LifecycleAttempt {
    pub task_id: String,
    pub connection_id: Option<String>,
    pub seq: u64,
    pub observed_at_ms: i64,
    pub event: LifecycleEvent,
}

/// One Artifact upload observed by the stub Hub after byte verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactUpload {
    pub task_id: String,
    pub artifact_id: String,
    pub metadata: ArtifactRegistrationRequest,
    pub bytes: Vec<u8>,
}

/// How the stub answers Deliverable Artifact/Link routes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DeliverableMode {
    /// Accept and acknowledge every operation.
    #[default]
    Success,
    /// Answer every operation with a retryable server error.
    Transient,
    /// Send response headers and then terminate the response body, modelling a network drop.
    Drop,
    /// Return a successful-looking receipt with a different Task ID.
    MismatchTask,
    /// Return a successful-looking receipt with a different Artifact or Link ID.
    MismatchId,
    /// Return a matching Artifact receipt with `confirmed: false`.
    Unconfirmed,
    /// Reject every operation permanently with a conflict.
    Reject,
}

/// The one-shot response for an Artifact PUT held while a replacement connection becomes
/// current.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelayedArtifactReply {
    /// `409 {"error":"StaleWrite"}`.
    StaleWrite,
    /// `409 {"error":"ArtifactConflict"}`.
    Conflict,
    /// `409` whose body is not JSON.
    Malformed,
}

/// Decrements one in-flight request counter when a route handler finishes or is cancelled.
pub(super) struct ActiveCount(Arc<AtomicUsize>);

impl ActiveCount {
    pub(super) fn enter(counter: &Arc<AtomicUsize>, peak: &Arc<AtomicUsize>) -> Self {
        let active = counter.fetch_add(1, Ordering::SeqCst) + 1;
        peak.fetch_max(active, Ordering::SeqCst);
        Self(Arc::clone(counter))
    }
}

impl Drop for ActiveCount {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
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
    /// The one metrics response the gate holds has already been consumed.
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
    /// Refuse these Tasks as if another Worker already held each one.
    pub(super) refused_claims: Arc<std::sync::Mutex<HashSet<String>>>,
    /// Slots the stub refuses with `409 SlotOccupied`, as if an orphan claim still held them.
    pub(super) occupied_slots: Arc<std::sync::Mutex<HashSet<String>>>,
    /// Fail every lifecycle Finish, so only a cancellation ACK can end handling.
    pub(super) finish_fails: bool,
    /// Fail every lifecycle post, after the attempt is observed.
    pub(super) lifecycle_fails: bool,
    /// Lose the reply to the first lifecycle report after accepting it.
    pub(super) lose_first_lifecycle_reply: Arc<AtomicBool>,
    /// Latest accepted lifecycle report for each Task, for exact-retry detection.
    pub(super) lifecycle_heads: Arc<std::sync::Mutex<HashMap<String, LifecycleReport>>>,
    /// The claim-captured Prompts and definition the stub answers every claim with.
    pub(super) claim_fixture: Arc<Mutex<Option<ClaimFixture>>>,
    /// The Executor kind the Hub resolves for a claim.
    pub(super) executor_kind: ExecutorKind,
    /// Return a server error for the first N Progress writes (a lost acknowledgement).
    pub(super) progress_failures: Arc<AtomicUsize>,
    /// Reject or ambiguously fail the Nth Activity request (1-based attempt index).
    pub(super) activity_fail_at: Option<(usize, StatusCode)>,
    pub(super) activity_attempts: Arc<AtomicUsize>,
    /// Hold the first committed Activity response until released.
    pub(super) activity_gate: Option<Arc<tokio::sync::Notify>>,
    pub(super) activity_gate_used: Arc<AtomicBool>,
    /// Rows accepted by the stub's idempotent `(taskId, seq)` Activity store.
    pub(super) activity_rows: Arc<std::sync::Mutex<BTreeMap<(String, u64), ActivityItem>>>,
    pub(super) activity_commits: Arc<std::sync::Mutex<Vec<ActivityCommit>>>,
    /// The digest the stub currently stores as the Task's Result.
    pub(super) result_sha: Arc<std::sync::Mutex<Option<String>>>,
    /// Answer a Result write with `200` and a body that is not a Result receipt.
    pub(super) malformed_result_reply: bool,
    /// An archive the Hub has already confirmed and therefore never accepts new bytes for.
    pub(super) initial_archive: Option<Arc<ConfirmedArchive>>,
    /// Refuse every archive PUT request, modelling an interrupted transfer.
    pub(super) archive_fails: Arc<AtomicBool>,
    /// Number of archive chunk requests observed, so a test can wait for an attempt.
    pub(super) archive_attempts: Arc<AtomicUsize>,
    /// Every archive PUT attempt with the virtual or wall-clock observation time.
    pub(super) archive_attempt_events: UnboundedSender<(String, tokio::time::Instant)>,
    /// Hold the first archive PUT for one Task until the test releases it.
    pub(super) archive_gate: Option<(String, Arc<tokio::sync::Notify>)>,
    /// The one-shot archive gate has already been consumed.
    pub(super) archive_gate_used: Arc<AtomicBool>,
    /// Hub-authoritative archive stamps returned by `GET /v1/tasks/{id}`.
    pub(super) archived_at_ms: Arc<std::sync::Mutex<std::collections::HashMap<String, i64>>>,
    /// How Deliverable Artifact/Link writes are answered.
    pub(super) deliverable_mode: Arc<std::sync::Mutex<DeliverableMode>>,
    /// Hold an Artifact PUT response after the upload is observed.
    pub(super) artifact_gate: Option<Arc<tokio::sync::Notify>>,
    pub(super) artifact_gate_used: Arc<AtomicBool>,
    /// Hold the first Artifact PUT response until `gate` is notified, then answer it with
    /// `reply`. Later Artifact PUTs use the ordinary success path.
    pub(super) delayed_artifact_reply: Option<(Arc<tokio::sync::Notify>, DelayedArtifactReply)>,
    /// The one-shot delayed Artifact response has already been consumed.
    pub(super) delayed_artifact_used: Arc<AtomicBool>,
    /// Number of Artifact PUT requests observed.
    pub(super) artifact_attempts: Arc<AtomicUsize>,
    /// Number of Link PUT requests observed.
    pub(super) link_attempts: Arc<AtomicUsize>,
    /// Number of Artifact DELETE requests observed.
    pub(super) artifact_delete_attempts: Arc<AtomicUsize>,
    /// Number of Link DELETE requests observed.
    pub(super) link_delete_attempts: Arc<AtomicUsize>,
    /// Artifact PUT requests currently being handled and their observed peak.
    pub(super) artifact_active: Arc<AtomicUsize>,
    pub(super) artifact_peak: Arc<AtomicUsize>,
    /// Hold every Artifact PUT response until the test releases them.
    pub(super) artifact_hold: Option<Arc<tokio::sync::watch::Sender<bool>>>,
    /// Connection token presented by each Artifact PUT, in arrival order.
    pub(super) artifact_connections: Arc<std::sync::Mutex<Vec<Option<String>>>>,
    /// Every verified Artifact upload attempt, including an idempotent replay.
    pub(super) artifact_uploads: Arc<std::sync::Mutex<Vec<ArtifactUpload>>>,
    /// The one committed Artifact for each `(taskId, artifactId)` key.
    pub(super) committed_artifacts:
        Arc<std::sync::Mutex<HashMap<(String, String), ArtifactUpload>>>,
    /// Worker-scoped Task reads observed, in flight, and their observed peak.
    pub(super) task_read_attempts: Arc<AtomicUsize>,
    pub(super) task_read_active: Arc<AtomicUsize>,
    pub(super) task_read_peak: Arc<AtomicUsize>,
    /// Hold every Worker-scoped Task read until the test releases them.
    pub(super) task_read_hold: Option<Arc<tokio::sync::watch::Sender<bool>>>,
    /// Number of WSS upgrades the stub accepted, so a test can prove no extra reconnect.
    pub(super) ws_connections: Arc<AtomicUsize>,
    /// Number of WSS pumps currently active.
    pub(super) ws_active: Arc<AtomicUsize>,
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
    occupied_slots: Arc<std::sync::Mutex<HashSet<String>>>,
    refused_claims: Arc<std::sync::Mutex<HashSet<String>>>,
    archive_fails: Arc<AtomicBool>,
    archive_attempts: Arc<AtomicUsize>,
    archive_attempt_events: UnboundedReceiver<(String, tokio::time::Instant)>,
    deliverable_mode: Arc<std::sync::Mutex<DeliverableMode>>,
    artifact_attempts: Arc<AtomicUsize>,
    link_attempts: Arc<AtomicUsize>,
    artifact_delete_attempts: Arc<AtomicUsize>,
    link_delete_attempts: Arc<AtomicUsize>,
    artifact_peak: Arc<AtomicUsize>,
    artifact_hold: Option<Arc<tokio::sync::watch::Sender<bool>>>,
    artifact_connections: Arc<std::sync::Mutex<Vec<Option<String>>>>,
    task_read_attempts: Arc<AtomicUsize>,
    task_read_peak: Arc<AtomicUsize>,
    task_read_hold: Option<Arc<tokio::sync::watch::Sender<bool>>>,
    ws_connections: Arc<AtomicUsize>,
    ws_active: Arc<AtomicUsize>,
    activity_rows: Arc<std::sync::Mutex<BTreeMap<(String, u64), ActivityItem>>>,
    activity_commits: Arc<std::sync::Mutex<Vec<ActivityCommit>>>,
    artifact_uploads: Arc<std::sync::Mutex<Vec<ArtifactUpload>>>,
    committed_artifacts: Arc<std::sync::Mutex<HashMap<(String, String), ArtifactUpload>>>,
    /// Hub-authoritative archive stamps returned to the Worker's Task read.
    archived_at_ms: Arc<std::sync::Mutex<std::collections::HashMap<String, i64>>>,
    /// Tear down the current Worker socket without stopping the stub Hub.
    disconnect: tokio::sync::broadcast::Sender<()>,
    /// Rebind this stub Hub on the same address after tearing down its listener.
    server: JoinHandle<()>,
    router: Router,
    address: SocketAddr,
    /// Keep at most a small number of stub-Hub scenarios alive at once. The suite spawns many
    /// real Worker runtimes and processes; without a cap, a highly parallel test runner starves
    /// them and unrelated report/claim waits time out.
    _serial: tokio::sync::OwnedSemaphorePermit,
}

impl StubHub {
    /// Change how subsequent Deliverable writes are answered.
    pub fn set_deliverable_mode(&self, mode: DeliverableMode) {
        *self.deliverable_mode.lock().unwrap() = mode;
    }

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
        self.send_welcome(5_000, 20_000);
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

    /// Stop refusing this Slot with `SlotOccupied`.
    pub fn release_slot(&self, slot: &str) {
        self.occupied_slots.lock().unwrap().remove(slot);
    }

    /// Refuse claims for `task_id` with `409 AlreadyClaimed`.
    pub fn refuse_claim(&self, task_id: &str) {
        self.refused_claims
            .lock()
            .unwrap()
            .insert(task_id.to_owned());
    }

    /// Drop the current session, stop the stub Hub, and start a fresh listener on the same
    /// address with a new connection token while retaining the recorded Hub state.
    pub async fn restart(&mut self, connection_id: &str) {
        self.server.abort();
        let _ = (&mut self.server).await;
        self.disconnect_worker();
        tokio::time::timeout(Duration::from_secs(5), async {
            while self.ws_active.load(Ordering::SeqCst) != 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the old Worker socket pump exited");
        self.rotate_connection(connection_id);
        let listener = TcpListener::bind(self.address)
            .await
            .expect("rebind stub hub");
        let router = self.router.clone();
        self.server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
    }

    /// Fail or allow archive PUT requests.
    pub fn set_archive_fails(&self, fails: bool) {
        self.archive_fails.store(fails, Ordering::SeqCst);
    }

    /// Number of archive chunk requests the stub has observed.
    pub fn archive_attempts(&self) -> usize {
        self.archive_attempts.load(Ordering::SeqCst)
    }

    /// Wait for the next archive PUT attempt and return its Task and observation time.
    pub async fn next_archive_attempt(&mut self) -> (String, tokio::time::Instant) {
        tokio::time::timeout(Duration::from_secs(120), self.archive_attempt_events.recv())
            .await
            .expect("worker never attempted an archive upload")
            .expect("archive attempt channel closed")
    }

    /// Number of Artifact PUT requests the stub has observed.
    pub fn artifact_attempts(&self) -> usize {
        self.artifact_attempts.load(Ordering::SeqCst)
    }

    /// Number of Link PUT requests the stub has observed.
    pub fn link_attempts(&self) -> usize {
        self.link_attempts.load(Ordering::SeqCst)
    }

    /// Number of Artifact DELETE requests the stub has observed.
    pub fn artifact_delete_attempts(&self) -> usize {
        self.artifact_delete_attempts.load(Ordering::SeqCst)
    }

    /// Number of Link DELETE requests the stub has observed.
    pub fn link_delete_attempts(&self) -> usize {
        self.link_delete_attempts.load(Ordering::SeqCst)
    }

    /// Peak concurrent Artifact PUT requests the stub handled.
    pub fn artifact_peak(&self) -> usize {
        self.artifact_peak.load(Ordering::SeqCst)
    }

    /// Release every Artifact PUT held by [`start_with_artifact_hold`].
    pub fn release_artifact_uploads(&self) {
        if let Some(hold) = &self.artifact_hold {
            hold.send_replace(true);
        }
    }

    /// Number of Worker-scoped Task reads observed by the stub.
    pub fn task_read_attempts(&self) -> usize {
        self.task_read_attempts.load(Ordering::SeqCst)
    }

    /// Peak concurrent Worker-scoped Task reads the stub handled.
    pub fn task_read_peak(&self) -> usize {
        self.task_read_peak.load(Ordering::SeqCst)
    }

    /// Release every Task read held by [`start_with_task_read_hold`].
    pub fn release_task_reads(&self) {
        if let Some(hold) = &self.task_read_hold {
            hold.send_replace(true);
        }
    }

    /// Activity commit receipts returned by the stub, in request order.
    pub fn activity_commits(&self) -> Vec<ActivityCommit> {
        self.activity_commits.lock().unwrap().clone()
    }

    /// The Task's committed Activity rows in sequence order.
    pub fn committed_activity(&self, task_id: &str) -> Vec<ActivityItem> {
        self.activity_rows
            .lock()
            .unwrap()
            .iter()
            .filter(|((stored_task, _), _)| stored_task == task_id)
            .map(|(_, item)| item.clone())
            .collect()
    }

    /// Every verified Artifact upload attempt, in request order.
    pub fn artifact_uploads(&self) -> Vec<ArtifactUpload> {
        self.artifact_uploads.lock().unwrap().clone()
    }

    /// The committed Artifacts, ordered by Task and Artifact ID.
    pub fn committed_artifacts(&self) -> Vec<ArtifactUpload> {
        let mut artifacts: Vec<_> = self
            .committed_artifacts
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect();
        artifacts.sort_by(|left, right| {
            (&left.task_id, &left.artifact_id).cmp(&(&right.task_id, &right.artifact_id))
        });
        artifacts
    }

    /// The connection token each Artifact PUT presented, in arrival order.
    pub fn artifact_connections(&self) -> Vec<Option<String>> {
        self.artifact_connections.lock().unwrap().clone()
    }

    /// Number of WSS upgrades the stub has accepted.
    pub fn connection_count(&self) -> usize {
        self.ws_connections.load(Ordering::SeqCst)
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
            seen |= matches!(
                report,
                Report::Lifecycle {
                    event: protocol::LifecycleEvent::Finish,
                    ..
                }
            );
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
    /// Acknowledge Worker heartbeats so a short-lease scenario keeps its session.
    pub(super) ack_heartbeats: bool,
    pub(super) lose_first_claim_reply: bool,
    pub(super) mismatch_first_claim: bool,
    pub(super) oversize_first_claim: bool,
    pub(super) claim_gate: Option<Arc<tokio::sync::Notify>>,
    pub(super) claim_refused: bool,
    pub(super) occupied_slots: Vec<String>,
    pub(super) finish_fails: bool,
    pub(super) lifecycle_fails: bool,
    pub(super) lose_first_lifecycle_reply: bool,
    pub(super) executor_kind: Option<ExecutorKind>,
    pub(super) progress_failures: usize,
    pub(super) activity_fail_at: Option<(usize, StatusCode)>,
    pub(super) activity_gate: Option<Arc<tokio::sync::Notify>>,
    /// A Result the stub already holds, so a replay is answered as a duplicate.
    pub(super) initial_result: Option<String>,
    /// Answer a Result write with `200` and a body that is not a Result receipt.
    pub(super) malformed_result_reply: bool,
    /// Refuse archive PUT requests.
    pub(super) archive_fails: bool,
    /// Hold the first archive PUT for this Task until its gate is notified.
    pub(super) archive_gate: Option<(String, Arc<tokio::sync::Notify>)>,
    /// An archive the Hub has already confirmed, with the facts it was confirmed under.
    pub(super) initial_archive: Option<ConfirmedArchive>,
    /// How Deliverable Artifact/Link writes are answered.
    pub(super) deliverable_mode: DeliverableMode,
    /// Hold Artifact PUT responses until released.
    pub(super) artifact_gate: Option<Arc<tokio::sync::Notify>>,
    /// Hold every Artifact PUT response until released.
    pub(super) artifact_hold: bool,
    /// Hold the first Artifact PUT and answer it with the configured 409 classification.
    pub(super) delayed_artifact_reply: Option<(Arc<tokio::sync::Notify>, DelayedArtifactReply)>,
    /// Hold every Worker-scoped Task read until released.
    pub(super) task_read_hold: bool,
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
    let occupied_slots = Arc::new(std::sync::Mutex::new(
        options.occupied_slots.into_iter().collect::<HashSet<_>>(),
    ));
    let refused_claims = Arc::new(std::sync::Mutex::new(HashSet::new()));
    let archive_fails = Arc::new(AtomicBool::new(options.archive_fails));
    let archive_attempts = Arc::new(AtomicUsize::new(0));
    let (archive_attempt_events_tx, archive_attempt_events) = mpsc::unbounded_channel();
    let deliverable_mode = Arc::new(std::sync::Mutex::new(options.deliverable_mode));
    let artifact_attempts = Arc::new(AtomicUsize::new(0));
    let link_attempts = Arc::new(AtomicUsize::new(0));
    let artifact_delete_attempts = Arc::new(AtomicUsize::new(0));
    let link_delete_attempts = Arc::new(AtomicUsize::new(0));
    let artifact_active = Arc::new(AtomicUsize::new(0));
    let artifact_peak = Arc::new(AtomicUsize::new(0));
    let artifact_hold = options
        .artifact_hold
        .then(|| Arc::new(tokio::sync::watch::channel(false).0));
    let task_read_attempts = Arc::new(AtomicUsize::new(0));
    let task_read_active = Arc::new(AtomicUsize::new(0));
    let task_read_peak = Arc::new(AtomicUsize::new(0));
    let task_read_hold = options
        .task_read_hold
        .then(|| Arc::new(tokio::sync::watch::channel(false).0));
    let artifact_connections = Arc::new(std::sync::Mutex::new(Vec::new()));
    let ws_connections = Arc::new(AtomicUsize::new(0));
    let ws_active = Arc::new(AtomicUsize::new(0));
    let delayed_artifact_used = Arc::new(AtomicBool::new(false));
    let activity_rows = Arc::new(std::sync::Mutex::new(BTreeMap::new()));
    let activity_commits = Arc::new(std::sync::Mutex::new(Vec::new()));
    let artifact_uploads = Arc::new(std::sync::Mutex::new(Vec::new()));
    let committed_artifacts = Arc::new(std::sync::Mutex::new(HashMap::new()));
    let archived_at_ms = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
    let state = HubState {
        reports: reports_tx,
        frames: frames_tx,
        cancel_sent: cancel_tx,
        outbound: Arc::new(Mutex::new(outbound)),
        authorized: authorized_tx,
        current_connection: Arc::clone(&current_connection),
        occupied_slots: Arc::clone(&occupied_slots),
        result_gate: options.result_gate,
        result_gate_used: Arc::new(AtomicBool::new(false)),
        progress_gate: options.progress_gate,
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
        refused_claims: Arc::clone(&refused_claims),
        finish_fails: options.finish_fails,
        lifecycle_fails: options.lifecycle_fails,
        lose_first_lifecycle_reply: Arc::new(AtomicBool::new(options.lose_first_lifecycle_reply)),
        lifecycle_heads: Arc::new(std::sync::Mutex::new(HashMap::new())),
        claim_fixture: Arc::new(Mutex::new(options.claim_fixture)),
        executor_kind: options.executor_kind.unwrap_or(ExecutorKind::Process),
        progress_failures: Arc::new(AtomicUsize::new(options.progress_failures)),
        activity_fail_at: options.activity_fail_at,
        activity_attempts: Arc::new(AtomicUsize::new(0)),
        activity_gate: options.activity_gate.clone(),
        activity_gate_used: Arc::new(AtomicBool::new(false)),
        activity_rows: Arc::clone(&activity_rows),
        activity_commits: Arc::clone(&activity_commits),
        result_sha: Arc::new(std::sync::Mutex::new(
            options
                .initial_result
                .as_deref()
                .map(protocol::result_sha256),
        )),
        malformed_result_reply: options.malformed_result_reply,
        initial_archive: options.initial_archive.map(Arc::new),
        archive_fails: Arc::clone(&archive_fails),
        disconnect: disconnect_tx.clone(),
        archive_attempts: Arc::clone(&archive_attempts),
        archive_attempt_events: archive_attempt_events_tx,
        archive_gate: options.archive_gate.clone(),
        archive_gate_used: Arc::new(AtomicBool::new(false)),
        archived_at_ms: Arc::clone(&archived_at_ms),
        deliverable_mode: Arc::clone(&deliverable_mode),
        artifact_gate: options.artifact_gate.clone(),
        artifact_gate_used: Arc::new(AtomicBool::new(false)),
        delayed_artifact_reply: options.delayed_artifact_reply,
        delayed_artifact_used,
        artifact_attempts: Arc::clone(&artifact_attempts),
        link_attempts: Arc::clone(&link_attempts),
        artifact_delete_attempts: Arc::clone(&artifact_delete_attempts),
        link_delete_attempts: Arc::clone(&link_delete_attempts),
        artifact_active,
        artifact_peak: Arc::clone(&artifact_peak),
        artifact_hold: artifact_hold.clone(),
        artifact_connections: Arc::clone(&artifact_connections),
        artifact_uploads: Arc::clone(&artifact_uploads),
        committed_artifacts: Arc::clone(&committed_artifacts),
        task_read_attempts: Arc::clone(&task_read_attempts),
        task_read_active,
        task_read_peak: Arc::clone(&task_read_peak),
        task_read_hold: task_read_hold.clone(),
        ws_connections: Arc::clone(&ws_connections),
        ws_active: Arc::clone(&ws_active),
    };
    let router = Router::new()
        .route("/v1/worker/connect", get(ws_handler))
        .route("/v1/worker/claim", post(claim))
        .route("/v1/worker/tasks/:task_id/progress", post(progress))
        .route("/v1/worker/tasks/:task_id/lifecycle", post(lifecycle))
        .route(
            "/v1/worker/tasks/:task_id/rounds/:number/result",
            post(round_result),
        )
        .route("/v1/worker/tasks/:task_id/activity", post(activity))
        .route("/v1/worker/tasks/:task_id/archive", put(archive_put))
        .route(
            "/v1/worker/tasks/:task_id/result",
            get(read_result).post(result),
        )
        .route(
            "/v1/worker/tasks/:task_id/deliverable/artifacts/:artifact_id",
            put(artifact_put).delete(artifact_delete),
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
    let restart_router = router.clone();
    let server = tokio::spawn(async move {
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
        occupied_slots,
        refused_claims,
        archive_fails,
        archive_attempts,
        archive_attempt_events,
        deliverable_mode,
        artifact_attempts,
        link_attempts,
        artifact_delete_attempts,
        link_delete_attempts,
        artifact_peak,
        artifact_hold,
        artifact_connections,
        task_read_attempts,
        task_read_peak,
        task_read_hold,
        ws_connections,
        ws_active,
        activity_rows,
        activity_commits,
        artifact_uploads,
        committed_artifacts,
        archived_at_ms,
        disconnect: disconnect_tx,
        server,
        router: restart_router,
        address,
        _serial: serial,
    }
}
