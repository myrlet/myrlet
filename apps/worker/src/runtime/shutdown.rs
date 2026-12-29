//! The Worker's single shutdown budget.
//!
//! `shutdownTimeoutMs` bounds the whole stop for non-Harness work, not just the wait before
//! cancellation. One absolute deadline is fixed when the drain starts; cancellation cleanup
//! is started early enough to finish inside that same deadline and is additionally capped by
//! it, so the process never runs past the configured bound.
//!
//! Live per-Task shim and Harness process groups are preserved across Worker shutdown for
//! restart recovery: shutdown does not signal them and exits without fabricating any lifecycle
//! or cancellation answer. A non-Harness cancellation that cannot be confirmed before the
//! deadline is left honestly unresolved for the same reason; the runtime never infers that an
//! execution died just because a connection dropped or a timeout elapsed.

use std::fmt;
use std::time::Duration;

use execution::CANCEL_ACK_BOUND;
use tokio::time::Instant;

/// Counts observed by one graceful shutdown drain.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct ShutdownSummary {
    pub(super) drained: usize,
    pub(super) cancelled: usize,
    pub(super) preserved: usize,
    pub(super) preserved_shims: usize,
    pub(super) unresolved: usize,
}

impl fmt::Display for ShutdownSummary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "shutdown drain summary: drained={} cancelled={} preserved={} preserved_shims={} unresolved={}",
            self.drained,
            self.cancelled,
            self.preserved,
            self.preserved_shims,
            self.unresolved
        )
    }
}

/// The single absolute drain deadline for one shutdown.
#[derive(Debug, Clone, Copy)]
pub(super) struct ShutdownBudget {
    deadline: Instant,
}

impl ShutdownBudget {
    /// Fix the deadline from the configured `shutdownTimeoutMs`.
    ///
    /// A zero budget still gets one instant, so the runtime performs one synchronous
    /// cancellation attempt rather than skipping cleanup entirely.
    pub(super) fn new(configured: Duration) -> Self {
        Self {
            deadline: Instant::now() + configured,
        }
    }

    /// When cancellation must begin so a full acknowledgement could still land by the
    /// deadline. Never earlier than now, and never later than the deadline itself, so a
    /// budget below [`CANCEL_ACK_BOUND`] (12 s) starts cancelling immediately.
    pub(super) fn cancel_at(&self) -> Instant {
        let now = Instant::now();
        (self.deadline - CANCEL_ACK_BOUND).max(now)
    }

    /// The time left until the deadline (zero once it has passed).
    pub(super) fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    /// Whether the deadline has already passed.
    pub(super) fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_budget_starts_cancelling_immediately() {
        let budget = ShutdownBudget::new(Duration::from_secs(4));
        // A 4 s budget cannot reserve a 12 s acknowledgement, so cancellation starts now.
        assert!(
            budget.cancel_at() <= Instant::now() + Duration::from_millis(50),
            "cancellation starts immediately when the budget is below CANCEL_ACK_BOUND"
        );
        assert!(!budget.expired());
        assert!(budget.remaining() <= Duration::from_secs(4));
    }

    #[test]
    fn a_large_budget_reserves_a_full_acknowledgement() {
        let budget = ShutdownBudget::new(Duration::from_secs(30));
        let now = Instant::now();
        let cancel_at = budget.cancel_at();
        // A 30 s budget waits ~18 s before cancelling, leaving a full 12 s acknowledgement.
        assert!(cancel_at > now + Duration::from_secs(15));
        assert!(cancel_at <= now + Duration::from_secs(19));
    }

    #[test]
    fn shutdown_summary_has_stable_verifiable_fields() {
        let summary = ShutdownSummary {
            drained: 1,
            cancelled: 2,
            preserved: 3,
            preserved_shims: 2,
            unresolved: 1,
        };
        assert_eq!(
            summary.to_string(),
            "shutdown drain summary: drained=1 cancelled=2 preserved=3 preserved_shims=2 unresolved=1"
        );
    }
}
