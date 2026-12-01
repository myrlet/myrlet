//! One coordinator for the Worker's session, claim, and drain state.
//!
//! The current connection token, the one pending claim, its attempt state, and the drain
//! flag live together under one short-lived mutex. They are decided as one step, so a claim
//! can never be marked attempted without a token captured **before** that transition, and
//! drain can never interleave between "this claim may be sent" and "the claim left".
//!
//! Claim attempt states:
//!
//! - `Unsent`: no request has ever polled the Hub. Drain may drop it: nothing was committed.
//! - `Attempting`: a request is being driven right now. Its outcome is not yet known.
//! - `OutcomeUnknown`: at least one request was driven and its answer was ambiguous (transport
//!   failure, timeout, or a superseded token). It may have committed, so it is always
//!   replayed, including after drain.
//!
//! This mutex only guards session/claim/drain coordination. Per-Task state lives in
//! [`super::registry::ActiveTaskRegistry`] with one independent lock per Task.

use std::sync::{Arc, Mutex, PoisonError};

use myrlet_protocol::ClaimTaskRequest;
use myrlet_worker::ExecutorAdapter;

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
/// against the new connection token after a reconnect.
pub(super) struct PendingClaim {
    pub(super) request: ClaimTaskRequest,
    pub(super) adapter: Arc<dyn ExecutorAdapter>,
    pub(super) state: ClaimState,
}

impl PendingClaim {
    pub(super) fn new(request: ClaimTaskRequest, adapter: Arc<dyn ExecutorAdapter>) -> Self {
        Self {
            request,
            adapter,
            state: ClaimState::Unsent,
        }
    }
}

/// One claim admitted to an attempt: the token was captured **before** the claim left
/// `Unsent`, in the same synchronous boundary that returns it to the caller.
pub(super) struct ClaimAttempt {
    pub(super) request: ClaimTaskRequest,
    pub(super) adapter: Arc<dyn ExecutorAdapter>,
    pub(super) connection_id: String,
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
    inner: Mutex<SessionState>,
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
    pub(super) fn pending_claim_sent(&self) -> Option<bool> {
        self.lock()
            .pending_claim
            .as_ref()
            .map(|claim| claim.state != ClaimState::Unsent)
    }

    pub(super) fn has_pending_claim(&self) -> bool {
        self.lock().pending_claim.is_some()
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

    /// Decide and start one attempt.
    ///
    /// Returns `None` when there is no claim, when drain began before any attempt (the claim
    /// is dropped here), or when no connection token exists (the claim stays `Unsent`, so it
    /// is still droppable). When `Some` is returned the claim is already `Attempting` and its
    /// token was captured **before** that transition; the caller must drive the reporter
    /// future immediately, with no await point in between.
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
        let claim = inner.pending_claim.as_mut()?;
        claim.state = ClaimState::Attempting;
        Some(ClaimAttempt {
            request: claim.request.clone(),
            adapter: Arc::clone(&claim.adapter),
            connection_id,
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
        PendingClaim::new(
            ClaimTaskRequest {
                task_id: TaskId::new(task),
                slot_id: SlotId::new("slot-1"),
                executor_kind: None,
            },
            Arc::new(ProcessAdapter::new(None, Vec::new())),
        )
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

    /// With a captured token the transition to attempted happens in the same synchronous
    /// step, and an ambiguous answer keeps the claim replayable after drain.
    #[test]
    fn an_attempted_unknown_claim_survives_drain_and_replays() {
        let coordinator = SessionCoordinator::default();
        coordinator.set_connection("conn_a".to_owned());
        coordinator.install(claim("task_unknown"));

        let attempt = coordinator
            .begin_attempt()
            .expect("a token and a claim admit an attempt");
        assert_eq!(attempt.connection_id, "conn_a");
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
