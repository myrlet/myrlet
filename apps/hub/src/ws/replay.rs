//! `worker.hello` cancellation replay: fail-closed delivery, supersession, and bounds.
//!
//! Replay writes directly to the socket (the outbound queue is not drained yet), stops as
//! soon as the session is superseded, and never holds the per-Worker fence across I/O.

use std::time::Duration;

use axum::extract::ws::Message;
use protocol::{TaskCancelPayload, WorkerId, WorkerWireKind};
use tokio::sync::mpsc;

use crate::state::{now_ms, HubState, Outbound};

use super::build_hub_frame;

/// Maximum time a `worker.hello` cancellation replay may hold session admission.
///
/// A stalled socket or an unusually large pending-cancel backlog ends the session instead
/// of keeping the Worker half-admitted; its next `worker.hello` retries the replay.
const CANCEL_REPLAY_TIMEOUT: Duration = Duration::from_secs(10);

/// Maximum time a failed replay's best-effort close frame may block teardown.
pub(super) const SESSION_CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

/// A cancellation replay that could not finish. The caller closes the session so the
/// Worker reconnects and `worker.hello` retries; no queue or scheduler is involved.
#[derive(Debug, thiserror::Error)]
pub(super) enum ReplayError {
    #[error("pending cancellations could not be read: {0}")]
    Store(#[from] store::StoreError),
    #[error("cancel replay socket write failed: {0}")]
    Socket(#[from] axum::Error),
    #[error("cancel replay exceeded its write bound")]
    TimedOut,
    #[error("cancel replay frame could not be encoded")]
    Encode,
}

/// Why a replay stopped.
pub(super) enum ReplayOutcome {
    /// Every pending cancellation was written.
    Complete,
    /// A newer connection replaced this session before replay finished; it owns delivery.
    Superseded,
}

/// Whether a newer session has replaced this one, or its outbound receiver was closed.
fn replay_superseded(
    state: &HubState,
    worker_id: &WorkerId,
    connection_id: &str,
    rx: &mpsc::Receiver<Outbound>,
) -> bool {
    rx.is_closed() || !state.is_current_connection(worker_id, connection_id)
}

/// Unregister a session whose replay failed, then best-effort close it.
///
/// Unregistration comes first: a replay that timed out may have stalled on this very
/// socket, and an unbounded close write must never keep the Worker advertised as online.
/// The close frame is therefore bounded and may be dropped.
pub(super) async fn close_after_replay_failure<S>(
    state: &HubState,
    worker_id: &WorkerId,
    connection_id: &str,
    socket: &mut S,
) where
    S: futures::Sink<Message, Error = axum::Error> + Unpin,
{
    close_after_replay_failure_within(
        state,
        worker_id,
        connection_id,
        socket,
        SESSION_CLOSE_TIMEOUT,
    )
    .await
}

/// [`close_after_replay_failure`] with an explicit close bound, so tests need not wait 1 s.
async fn close_after_replay_failure_within<S>(
    state: &HubState,
    worker_id: &WorkerId,
    connection_id: &str,
    socket: &mut S,
    limit: Duration,
) where
    S: futures::Sink<Message, Error = axum::Error> + Unpin,
{
    state.unregister_connection(worker_id, connection_id);
    let close = Message::Close(Some(axum::extract::ws::CloseFrame {
        code: 1011,
        reason: "cancel replay failed".into(),
    }));
    let _ = tokio::time::timeout(limit, super::write_message(socket, close)).await;
}

/// Replay one `task.cancel` for each retained Task whose cancellation is still unacknowledged.
///
/// Frames are written straight to the socket in store order: the outbound queue is not yet
/// drained here, so queueing them would drop every replay past [`crate::state::CONNECTION_QUEUE`]. The
/// loop stops as soon as this session is superseded, never holds the per-Worker fence across
/// socket I/O, and is bounded by [`CANCEL_REPLAY_TIMEOUT`] so a stalled socket cannot hold
/// session admission.
pub(super) async fn replay_cancels<S>(
    state: &HubState,
    worker_id: &WorkerId,
    connection_id: &str,
    rx: &mpsc::Receiver<Outbound>,
    retained_task_ids: Vec<protocol::TaskId>,
    socket: &mut S,
) -> Result<ReplayOutcome, ReplayError>
where
    S: futures::Sink<Message, Error = axum::Error> + Unpin,
{
    replay_cancels_within(
        state,
        worker_id,
        connection_id,
        rx,
        retained_task_ids,
        socket,
        CANCEL_REPLAY_TIMEOUT,
    )
    .await
}

/// [`replay_cancels`] with an explicit admission bound, so tests need not wait 10 s.
async fn replay_cancels_within<S>(
    state: &HubState,
    worker_id: &WorkerId,
    connection_id: &str,
    rx: &mpsc::Receiver<Outbound>,
    retained_task_ids: Vec<protocol::TaskId>,
    socket: &mut S,
    limit: Duration,
) -> Result<ReplayOutcome, ReplayError>
where
    S: futures::Sink<Message, Error = axum::Error> + Unpin,
{
    if retained_task_ids.is_empty() {
        return Ok(ReplayOutcome::Complete);
    }
    if replay_superseded(state, worker_id, connection_id, rx) {
        return Ok(ReplayOutcome::Superseded);
    }
    // The Store read and every socket write share one admission bound, so neither a slow
    // read nor a stalled socket can keep the Worker half-admitted indefinitely.
    let replay = async {
        let cancels = state
            .store
            .unacknowledged_cancels(worker_id.clone(), retained_task_ids)
            .await?;
        for (task_id, reason) in cancels {
            if replay_superseded(state, worker_id, connection_id, rx) {
                return Ok(ReplayOutcome::Superseded);
            }
            let payload = TaskCancelPayload { task_id, reason };
            // Skipping an unencodable frame would admit the session with that cancellation
            // undelivered. Fail closed so `worker.hello` retries it.
            let Some(frame) =
                build_hub_frame(WorkerWireKind::TaskCancel, worker_id, now_ms(), payload)
            else {
                return Err(ReplayError::Encode);
            };
            super::write_message(socket, Message::Text(frame)).await?;
        }
        Ok::<ReplayOutcome, ReplayError>(ReplayOutcome::Complete)
    };
    match tokio::time::timeout(limit, replay).await {
        Ok(outcome) => outcome,
        Err(_) => Err(ReplayError::TimedOut),
    }
}

/// Cancellation replay failure paths: Store errors fail closed, a superseded session stops
/// promptly, and a stalled socket is bounded.
#[cfg(test)]
mod replay_tests {
    use std::pin::Pin;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Waker};
    use std::time::{Duration, Instant};

    use futures::Sink;
    use protocol::{MyrletHome, TaskId, WorkerId};
    use store::HubStore;
    use tokio::sync::mpsc;

    use super::*;
    use crate::config::HubConfig;
    use crate::state::{LiveWorker, Outbound, CONNECTION_QUEUE};

    const REPLAY_WORKER: &str = "0000000000000000";

    fn replay_state() -> (tempfile::TempDir, HubState) {
        let home = tempfile::tempdir().unwrap();
        let config = HubConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            home: MyrletHome::resolve(Some(home.path())).unwrap(),
            shutdown_timeout_ms: 1_000,
            ui_enabled: false,
            archive_retention_days: None,
            webhooks: Vec::new(),
            mcp: Default::default(),
        };
        let state = HubState::new(config, Arc::new(HubStore::open_in_memory().unwrap()));
        (home, state)
    }

    /// Seed `count` cancelled Tasks claimed by the replay Worker, all awaiting an answer.
    async fn seed_cancels(state: &HubState, count: usize) -> Vec<TaskId> {
        let mut sql = format!("INSERT INTO workers (worker_id,token_sha256,revoked,approval,permission_tier,created_at_ms) VALUES ('{REPLAY_WORKER}','fixture',0,'approved','worker',1);");
        let mut ids = Vec::with_capacity(count);
        for index in 0..count {
            let id = format!("RPY{index:013}");
            sql.push_str(&format!(
                "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
                 status, cancel_state, created_at_ms, updated_at_ms) \
                 VALUES ('{id}', '{id}', 1, 'general', 't', '{{}}', 'cancelled', NULL, 1, 1); \
                 INSERT INTO task_claims(task_id, worker_id, slot_id, executor_kind, claimed_at_ms, claimed_context_json) \
                 VALUES ('{id}', '{REPLAY_WORKER}', 'slot-{}', 'process', 1, '{{}}');", index+1
            ));
            ids.push(TaskId::new(id).unwrap());
        }
        state.store.execute_test_sql(sql).await.unwrap();
        ids
    }

    /// A sink that records frames and blocks at a chosen write until the test opens it.
    struct Gate {
        open: AtomicBool,
        block_at: usize,
        frames: AtomicUsize,
        waker: Mutex<Option<Waker>>,
    }

    impl Gate {
        fn ready() -> Arc<Self> {
            let gate = Self::closed_at(usize::MAX);
            gate.open.store(true, Ordering::SeqCst);
            gate
        }

        fn closed_at(block_at: usize) -> Arc<Self> {
            Arc::new(Self {
                open: AtomicBool::new(false),
                block_at,
                frames: AtomicUsize::new(0),
                waker: Mutex::new(None),
            })
        }

        fn frames(&self) -> usize {
            self.frames.load(Ordering::SeqCst)
        }

        fn open(&self) {
            self.open.store(true, Ordering::SeqCst);
            if let Some(waker) = self.waker.lock().unwrap().take() {
                waker.wake();
            }
        }
    }

    struct RecordingSink {
        gate: Arc<Gate>,
    }

    impl RecordingSink {
        fn new(gate: Arc<Gate>) -> Self {
            Self { gate }
        }
    }

    impl Sink<Message> for RecordingSink {
        type Error = axum::Error;

        fn poll_ready(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
            let this = self.get_mut();
            if this.gate.open.load(Ordering::SeqCst)
                || this.gate.frames.load(Ordering::SeqCst) < this.gate.block_at
            {
                Poll::Ready(Ok(()))
            } else {
                *this.gate.waker.lock().unwrap() = Some(cx.waker().clone());
                Poll::Pending
            }
        }

        fn start_send(self: Pin<&mut Self>, _item: Message) -> Result<(), Self::Error> {
            self.get_mut().gate.frames.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn poll_flush(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn poll_close(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }
    }

    fn install(
        state: &HubState,
        worker: &WorkerId,
        connection_id: &str,
    ) -> mpsc::Receiver<Outbound> {
        let (tx, rx) = mpsc::channel(CONNECTION_QUEUE);
        state.install_connection(
            worker.clone(),
            LiveWorker {
                connection_id: connection_id.to_string(),
                tx,
            },
        );
        rx
    }

    async fn wait_for_frames(gate: &Gate, expected: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while gate.frames() < expected {
            assert!(Instant::now() < deadline, "replay made no progress");
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn a_store_failure_is_reported_instead_of_admitting_the_session() {
        let (_home, state) = replay_state();
        let worker = WorkerId::new(REPLAY_WORKER).unwrap();
        let rx = install(&state, &worker, "conn_replay");
        state
            .store
            .execute_test_sql("ALTER TABLE tasks RENAME TO tasks_unavailable".to_string())
            .await
            .unwrap();
        let gate = Gate::ready();
        let mut sink = RecordingSink::new(gate.clone());

        let error = replay_cancels(
            &state,
            &worker,
            "conn_replay",
            &rx,
            vec![TaskId::new("ABCDEFGHJKMNPQRT").unwrap()],
            &mut sink,
        )
        .await
        .err()
        .expect("a Store failure must not report success");

        assert!(matches!(error, ReplayError::Store(_)), "{error}");
        assert_eq!(gate.frames(), 0);
    }

    #[tokio::test]
    async fn a_large_backlog_is_delivered_beyond_the_outbound_queue_depth() {
        let (_home, state) = replay_state();
        let worker = WorkerId::new(REPLAY_WORKER).unwrap();
        let rx = install(&state, &worker, "conn_replay");
        let backlog = CONNECTION_QUEUE + 44;
        let ids = seed_cancels(&state, backlog).await;
        let gate = Gate::ready();
        let mut sink = RecordingSink::new(gate.clone());

        let outcome = replay_cancels(&state, &worker, "conn_replay", &rx, ids, &mut sink)
            .await
            .unwrap();

        assert!(matches!(outcome, ReplayOutcome::Complete));
        assert_eq!(gate.frames(), backlog);
    }

    #[tokio::test]
    async fn a_superseded_session_stops_replay_promptly() {
        let (_home, state) = replay_state();
        let worker = WorkerId::new(REPLAY_WORKER).unwrap();
        let rx = install(&state, &worker, "conn_old");
        let backlog = CONNECTION_QUEUE + 44;
        let ids = seed_cancels(&state, backlog).await;
        // Let the first frame through, then hold the second write while the test replaces
        // the connection.
        let gate = Gate::closed_at(1);
        let mut sink = RecordingSink::new(gate.clone());

        let replay = {
            let state = state.clone();
            let worker = worker.clone();
            tokio::spawn(async move {
                replay_cancels(&state, &worker, "conn_old", &rx, ids, &mut sink).await
            })
        };
        // The first frame is written, then the sink holds the second write.
        wait_for_frames(&gate, 1).await;

        // A replacement drops this session's outbound sender.
        let (new_tx, _new_rx) = mpsc::channel(CONNECTION_QUEUE);
        state
            .register_connection(
                worker.clone(),
                LiveWorker {
                    connection_id: "conn_new".to_string(),
                    tx: new_tx,
                },
            )
            .await;
        gate.open();

        let outcome = replay.await.unwrap().unwrap();
        assert!(matches!(outcome, ReplayOutcome::Superseded));
        assert!(
            gate.frames() <= 2,
            "replay wrote {} of {backlog} frames after supersession",
            gate.frames()
        );
        assert!(state.is_current_connection(&worker, "conn_new"));
    }

    /// A replay that timed out may have stalled on the socket itself. Teardown must
    /// unregister the connection first, then bound the close write instead of blocking on it.
    #[tokio::test]
    async fn a_failed_replay_unregisters_before_a_stalled_close() {
        let (_home, state) = replay_state();
        let worker = WorkerId::new(REPLAY_WORKER).unwrap();
        let _rx = install(&state, &worker, "conn_replay");
        let gate = Gate::closed_at(0);
        let mut sink = RecordingSink::new(gate.clone());

        let started = Instant::now();
        close_after_replay_failure_within(
            &state,
            &worker,
            "conn_replay",
            &mut sink,
            Duration::from_millis(20),
        )
        .await;

        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(
            !state.is_online(&worker),
            "teardown must not wait for a stalled close write"
        );
        assert!(state.current_connection(&worker).is_none());
        assert_eq!(
            gate.frames(),
            0,
            "the stalled close frame was never written"
        );
    }

    #[tokio::test]
    async fn a_stalled_live_write_expires_without_renewing_the_lease() {
        let gate = Gate::closed_at(0);
        let mut sink = RecordingSink::new(gate.clone());
        let deadline = tokio::time::Instant::now() + Duration::from_millis(20);
        let sent = tokio::time::timeout(
            Duration::from_secs(1),
            crate::ws::send_message(&mut sink, Message::Text("hint".into()), deadline),
        )
        .await
        .expect("blocked send must release the session");
        assert!(!sent);
        assert_eq!(gate.frames(), 0);
    }

    /// A socket error is not success: the session must close and the next hello retries.
    #[tokio::test]
    async fn a_socket_write_error_fails_the_replay() {
        let (_home, state) = replay_state();
        let worker = WorkerId::new(REPLAY_WORKER).unwrap();
        let rx = install(&state, &worker, "conn_replay");
        let ids = seed_cancels(&state, 1).await;

        struct FailingSink;
        impl Sink<Message> for FailingSink {
            type Error = axum::Error;

            fn poll_ready(
                self: Pin<&mut Self>,
                _cx: &mut Context<'_>,
            ) -> Poll<Result<(), Self::Error>> {
                Poll::Ready(Ok(()))
            }

            fn start_send(self: Pin<&mut Self>, _item: Message) -> Result<(), Self::Error> {
                Err(axum::Error::new(std::io::Error::other("broken pipe")))
            }

            fn poll_flush(
                self: Pin<&mut Self>,
                _cx: &mut Context<'_>,
            ) -> Poll<Result<(), Self::Error>> {
                Poll::Ready(Ok(()))
            }

            fn poll_close(
                self: Pin<&mut Self>,
                _cx: &mut Context<'_>,
            ) -> Poll<Result<(), Self::Error>> {
                Poll::Ready(Ok(()))
            }
        }

        let error = replay_cancels(&state, &worker, "conn_replay", &rx, ids, &mut FailingSink)
            .await
            .err()
            .expect("a socket failure must not report success");
        assert!(matches!(error, ReplayError::Socket(_)), "{error}");
    }

    #[tokio::test]
    async fn a_stalled_socket_is_bounded() {
        let (_home, state) = replay_state();
        let worker = WorkerId::new(REPLAY_WORKER).unwrap();
        let rx = install(&state, &worker, "conn_replay");
        let ids = seed_cancels(&state, 1).await;
        let gate = Gate::closed_at(0);
        let mut sink = RecordingSink::new(gate.clone());

        let started = Instant::now();
        let error = replay_cancels_within(
            &state,
            &worker,
            "conn_replay",
            &rx,
            ids,
            &mut sink,
            Duration::from_millis(50),
        )
        .await
        .err()
        .expect("a stalled write must not report success");

        assert!(matches!(error, ReplayError::TimedOut), "{error}");
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(gate.frames(), 0);
    }
}
