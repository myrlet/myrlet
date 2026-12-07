//! One coordinator for the Worker's session, claim, and drain state.
//!
//! The current connection token, the one pending claim, its attempt state, and the drain
//! flag live together under one short-lived mutex. They are decided as one step, so a claim
//! can never be marked attempted without a token captured **before** that transition, and
//! drain can never interleave between "this claim may be sent" and "the claim left".
//!
//! Claim attempt states:
//!
//! - `Unsent`: no request has ever been polled. Selecting a claim does not change this, so
//!   drain may still drop it: starting an async claim call commits nothing.
//! - `Attempting`: the reporter's request was actually polled on its first `Pending`, so a
//!   request is being driven right now. Its outcome is not yet known.
//! - `OutcomeUnknown`: at least one request was driven and its answer was ambiguous (transport
//!   failure, timeout, or a superseded token). It may have committed, so it is always
//!   replayed, including after drain.
//!
//! This mutex only guards session/claim/drain coordination. Per-Task state lives in
//! [`super::registry::ActiveTaskRegistry`] with one independent lock per Task.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use myrlet_protocol::ClaimTaskRequest;
use myrlet_protocol::ExecutorKind;
use myrlet_worker::ExecutorAdapter;

/// The advertised Executor adapters of the configuration that selected a claim.
///
/// Captured together with the claim under the coordinator lock, so admission resolves the
/// Hub-committed kind against the inventory reported when the claim was sent, never a
/// later `worker.yaml` reload. Cloning shares the map; adapters are immutable.
#[derive(Clone)]
pub(super) struct AdapterSnapshot(Arc<HashMap<ExecutorKind, Arc<dyn ExecutorAdapter>>>);

impl AdapterSnapshot {
    pub(super) fn new(adapters: HashMap<ExecutorKind, Arc<dyn ExecutorAdapter>>) -> Self {
        Self(Arc::new(adapters))
    }

    /// The adapter for one advertised kind, or `None` when that kind was not configured.
    pub(super) fn adapter(&self, kind: ExecutorKind) -> Option<Arc<dyn ExecutorAdapter>> {
        self.0.get(&kind).cloned()
    }
}

/// How far one claim has progressed toward the Hub.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClaimState {
    /// Never attempted: droppable by drain.
    Unsent,
    /// A request is being driven and its outcome is not settled.
    Attempting,
    /// A request was driven and its outcome is unknown: replay it.
    OutcomeUnknown,
}

/// One claim the Worker has sent and not yet resolved: the same Task and Slot are retried
/// against the new connection token after a reconnect, with the same adapter snapshot.
pub(super) struct PendingClaim {
    pub(super) request: ClaimTaskRequest,
    /// The Executor adapters advertised when this claim was selected. Admission resolves the
    /// Hub-committed kind only here, so a reload cannot substitute another kind.
    pub(super) adapters: AdapterSnapshot,
    pub(super) state: ClaimState,
}

impl PendingClaim {
    pub(super) fn new(request: ClaimTaskRequest, adapters: AdapterSnapshot) -> Self {
        Self {
            request,
            adapters,
            state: ClaimState::Unsent,
        }
    }
}

/// One claim selected for an attempt: the token was captured before anything was sent.
///
/// Selection alone sends no request and does not change the claim's state. The caller must
/// call [`ClaimAttempt::first_poll`] from the first `Poll` of the reporter request, which is
/// the only point where the claim becomes `Attempting`.
pub(super) struct ClaimAttempt {
    pub(super) request: ClaimTaskRequest,
    pub(super) connection_id: String,
    state: Arc<Mutex<SessionState>>,
}

impl ClaimAttempt {
    /// Record that the reporter request was polled for the first time, and decide whether that
    /// request may proceed.
    ///
    /// Returns `false` when drain began after selection but before this first `Poll`: the
    /// never-polled claim is dropped under the same lock that set `draining`, so the caller
    /// must not poll the reporter future at all. Exactly one of the two — a first poll or
    /// `begin_drain` — observes the claim as `Unsent`, so the outcome is deterministic.
    pub(super) fn first_poll(&self) -> bool {
        let mut inner = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let draining = inner.draining;
        let Some(claim) = inner.pending_claim.as_mut() else {
            // A resolved claim has left `pending_claim`; there is nothing to send.
            return true;
        };
        if claim.state != ClaimState::Unsent {
            // Already being driven (`Attempting`) or replayed (`OutcomeUnknown`); never
            // downgraded, and drain never discards it.
            return true;
        }
        if draining {
            // Drain happened between selection and this first `Poll`: no request was sent,
            // so drop the claim instead of leaving it droppable.
            inner.pending_claim = None;
            false
        } else {
            claim.state = ClaimState::Attempting;
            true
        }
    }
}

#[derive(Default)]
struct SessionState {
    connection: Option<String>,
    pending_claim: Option<PendingClaim>,
    draining: bool,
}

/// The Worker's current session and claim coordination state.
#[derive(Default)]
pub(crate) struct SessionCoordinator {
    inner: Arc<Mutex<SessionState>>,
}

impl SessionCoordinator {
    fn lock(&self) -> std::sync::MutexGuard<'_, SessionState> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The current connection token, or `None` while no session is established.
    pub(super) fn connection_id(&self) -> Option<String> {
        self.lock().connection.clone()
    }

    /// Record the token `hub.welcome` provided.
    pub(super) fn set_connection(&self, connection_id: String) {
        self.lock().connection = Some(connection_id);
    }

    /// Drop the session token. Reports then wait for the next `hub.welcome`.
    pub(super) fn clear_connection(&self) {
        self.lock().connection = None;
    }

    /// A write used a superseded token. Returns `true` when `used` was still current and was
    /// dropped, so the caller reconnects for a fresh token.
    pub(super) fn stale_write(&self, used: &str) -> bool {
        let mut inner = self.lock();
        if inner.connection.as_deref() == Some(used) {
            inner.connection = None;
            true
        } else {
            false
        }
    }

    /// Enter drain mode. Returns `true` when this call made the transition, so the caller can
    /// log it once. The flag is set under the same lock that decides whether a claim is sent.
    pub(super) fn begin_drain(&self) -> bool {
        let mut inner = self.lock();
        if inner.draining {
            return false;
        }
        inner.draining = true;
        true
    }

    pub(super) fn is_draining(&self) -> bool {
        self.lock().draining
    }

    /// Whether a claim is pending, and whether any request was ever attempted for it.
    #[cfg(test)]
    pub(super) fn pending_claim_sent(&self) -> Option<bool> {
        self.lock()
            .pending_claim
            .as_ref()
            .map(|claim| claim.state != ClaimState::Unsent)
    }

    pub(super) fn has_pending_claim(&self) -> bool {
        self.lock().pending_claim.is_some()
    }

    /// Snapshot the committed claim's identity and advertised adapters without resolving it.
    ///
    /// A Hub-committed claim remains pending until local registration is durable. Admission
    /// failure therefore reconnects and replays the same claim instead of stranding it.
    pub(super) fn pending_admission(&self) -> Option<(ClaimTaskRequest, AdapterSnapshot)> {
        self.lock()
            .pending_claim
            .as_ref()
            .map(|claim| (claim.request.clone(), claim.adapters.clone()))
    }

    /// Install one claim selected from a wakeup. The caller has already proven none is pending.
    pub(super) fn install(&self, claim: PendingClaim) {
        let mut inner = self.lock();
        debug_assert!(
            inner.pending_claim.is_none(),
            "a second claim must never replace a pending one"
        );
        inner.pending_claim = Some(claim);
    }

    /// Decide and select one attempt.
    ///
    /// Returns `None` when there is no claim, when drain began before any request was polled
    /// (the claim is dropped here), or when no connection token exists (the claim stays
    /// `Unsent`, so it is still droppable). When `Some` is returned the token is captured but
    /// the claim is still `Unsent`: the caller must poll the reporter request, and call
    /// [`ClaimAttempt::first_poll`] from that first `Poll`, which is what makes the decision
    /// final.
    pub(super) fn begin_attempt(&self) -> Option<ClaimAttempt> {
        let mut inner = self.lock();
        // Drain only discards a claim whose request never began.
        if inner.draining
            && inner
                .pending_claim
                .as_ref()
                .is_some_and(|claim| claim.state == ClaimState::Unsent)
        {
            inner.pending_claim = None;
            return None;
        }
        // A missing token must never advance the claim's state.
        let connection_id = inner.connection.clone()?;
        let claim = inner.pending_claim.as_ref()?;
        Some(ClaimAttempt {
            request: claim.request.clone(),
            connection_id,
            state: Arc::clone(&self.inner),
        })
    }

    /// The request's answer was ambiguous: it may have committed, so keep it for replay even
    /// if drain has begun.
    pub(super) fn mark_outcome_unknown(&self) {
        if let Some(claim) = self.lock().pending_claim.as_mut() {
            claim.state = ClaimState::OutcomeUnknown;
        }
    }

    /// A definite answer resolved the claim (admitted, lost the race, or refused).
    pub(super) fn take_pending(&self) -> Option<PendingClaim> {
        self.lock().pending_claim.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use myrlet_protocol::{SlotId, TaskId};
    use myrlet_worker::ProcessAdapter;

    fn claim(task: &str) -> PendingClaim {
        let adapters: HashMap<ExecutorKind, Arc<dyn ExecutorAdapter>> = HashMap::from([(
            ExecutorKind::Process,
            Arc::new(ProcessAdapter::new(None, Vec::new())) as Arc<dyn ExecutorAdapter>,
        )]);
        PendingClaim::new(
            ClaimTaskRequest {
                task_id: TaskId::new(task),
                slot_id: SlotId::new("slot-1"),
                executor_kind: None,
            },
            AdapterSnapshot::new(adapters),
        )
    }

    /// A committed kind is admitted only from the adapter snapshot captured with the claim.
    /// A later configuration whose default is another kind is a different snapshot and must
    /// never supply the adapter a committed `codex` Task starts.
    #[test]
    fn a_committed_codex_claim_keeps_the_codex_adapter_captured_with_the_claim() {
        use crate::config::{ExecutorConfig, WorkerConfig};

        fn config(order: [ExecutorKind; 2]) -> WorkerConfig {
            WorkerConfig {
                hub: "http://127.0.0.1:1".to_owned(),
                hub_ca_file: None,
                shutdown_timeout_ms: None,
                slots: 1,
                capabilities: Vec::new(),
                executors: order
                    .into_iter()
                    .map(|kind| ExecutorConfig {
                        kind,
                        path: Some("/bin/true".into()),
                        args: None,
                        models: Vec::new(),
                        session_dir: None,
                    })
                    .collect(),
            }
        }
        fn codex(config: &WorkerConfig) -> Arc<dyn ExecutorAdapter> {
            config
                .build_adapters()
                .into_iter()
                .find_map(|(kind, adapter)| (kind == ExecutorKind::Codex).then_some(adapter))
                .expect("configured codex")
        }

        let at_claim = config([ExecutorKind::Process, ExecutorKind::Codex]);
        let reordered = config([ExecutorKind::Codex, ExecutorKind::Process]);
        assert_eq!(at_claim.resolve_kind(None), Some(ExecutorKind::Process));
        assert_eq!(reordered.resolve_kind(None), Some(ExecutorKind::Codex));
        let at_claim_adapters: HashMap<_, _> = at_claim.build_adapters().into_iter().collect();
        let advertised = at_claim_adapters[&ExecutorKind::Codex].clone();
        let later = codex(&reordered);

        let coordinator = SessionCoordinator::default();
        coordinator.install(PendingClaim::new(
            ClaimTaskRequest {
                task_id: TaskId::new("task_codex"),
                slot_id: SlotId::new("slot-1"),
                executor_kind: None,
            },
            AdapterSnapshot::new(at_claim_adapters),
        ));

        let (_, snapshot) = coordinator.pending_admission().expect("a pending claim");
        let admitted = snapshot
            .adapter(ExecutorKind::Codex)
            .expect("codex was advertised when the claim was selected");
        assert!(Arc::ptr_eq(&admitted, &advertised));
        assert!(
            !Arc::ptr_eq(&admitted, &later),
            "a reordered configuration must not supply admission's adapter"
        );
        assert!(
            snapshot.adapter(ExecutorKind::Pi).is_none(),
            "a kind absent from the snapshot is never resolved from elsewhere"
        );
    }

    /// A claim admitted with no usable token is never advanced to attempted, so drain can
    /// still drop it: the token-loss window leaves a droppable claim.
    #[test]
    fn a_missing_token_leaves_the_claim_unsent_and_droppable_by_drain() {
        let coordinator = SessionCoordinator::default();
        coordinator.install(claim("task_token_loss"));
        assert_eq!(coordinator.pending_claim_sent(), Some(false));

        assert!(coordinator.begin_attempt().is_none());
        assert_eq!(
            coordinator.pending_claim_sent(),
            Some(false),
            "no token must never mark the claim attempted"
        );

        assert!(coordinator.begin_drain());
        assert!(coordinator.begin_attempt().is_none());
        assert_eq!(
            coordinator.pending_claim_sent(),
            None,
            "drain drops a claim whose request never began"
        );
    }

    /// A claim installed and selected (with a token) but not yet polled stays `Unsent`, and
    /// drain between selection and the first poll drops it: the async call existing proves
    /// nothing about whether a request was ever sent.
    #[test]
    fn drain_between_selection_and_first_poll_drops_the_never_polled_claim() {
        let coordinator = SessionCoordinator::default();
        coordinator.set_connection("conn_race".to_owned());
        coordinator.install(claim("task_race"));

        let attempt = coordinator
            .begin_attempt()
            .expect("a token and a claim select an attempt");
        assert_eq!(
            coordinator.pending_claim_sent(),
            Some(false),
            "selection alone must not mark the claim attempted"
        );

        // Drain wins the race before the reporter request is polled.
        assert!(coordinator.begin_drain());
        assert!(
            !attempt.first_poll(),
            "the first poll must refuse to drive a claim drain already owns"
        );
        assert_eq!(
            coordinator.pending_claim_sent(),
            None,
            "a never-polled claim is dropped, not replayed"
        );
        assert!(coordinator.begin_attempt().is_none());
    }

    /// The opposite order is deterministic too: when the first poll wins, the claim is
    /// `Attempting` and a later drain never discards it.
    #[test]
    fn a_first_poll_before_drain_wins_the_claim_for_replay() {
        let coordinator = SessionCoordinator::default();
        coordinator.set_connection("conn_race".to_owned());
        coordinator.install(claim("task_poll_first"));

        let attempt = coordinator
            .begin_attempt()
            .expect("a token and a claim select an attempt");
        assert!(attempt.first_poll());
        assert_eq!(coordinator.pending_claim_sent(), Some(true));

        assert!(coordinator.begin_drain());
        assert_eq!(
            coordinator.pending_claim_sent(),
            Some(true),
            "drain never discards a claim whose request was actually polled"
        );
    }

    /// With a captured token the transition to attempted happens at the first poll, and an
    /// ambiguous answer keeps the claim replayable after drain.
    #[test]
    fn an_attempted_unknown_claim_survives_drain_and_replays() {
        let coordinator = SessionCoordinator::default();
        coordinator.set_connection("conn_a".to_owned());
        coordinator.install(claim("task_unknown"));

        let attempt = coordinator
            .begin_attempt()
            .expect("a token and a claim admit an attempt");
        assert_eq!(attempt.connection_id, "conn_a");
        assert!(attempt.first_poll());
        assert_eq!(coordinator.pending_claim_sent(), Some(true));

        coordinator.mark_outcome_unknown();
        assert!(coordinator.begin_drain());
        assert_eq!(
            coordinator.pending_claim_sent(),
            Some(true),
            "drain never discards an attempted claim with an unknown outcome"
        );

        let replay = coordinator
            .begin_attempt()
            .expect("an unknown claim replays even while draining");
        assert_eq!(replay.request.task_id, TaskId::new("task_unknown"));
        assert_eq!(replay.connection_id, "conn_a");
    }
}
