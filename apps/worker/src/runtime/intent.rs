//! Durable pending-intent classification and monotonic observation stamps.
//!
//! Progress and Result reconciliation follow the same rules: replay an outstanding intent
//! byte-identically, send nothing when the Hub already holds the current content, and
//! otherwise build a fresh intent under a stamp strictly after every persisted one. Keeping
//! one implementation here means those rules cannot drift apart between the two paths.

use std::time::Duration;

/// Attempts at one final local Progress/Result read. A Harness-owned file can still be
/// settling when handling ends; a torn read is retried briefly instead of being mistaken
/// for "no value".
pub(super) const FINAL_READ_ATTEMPTS: usize = 4;

/// Delay between final read attempts (about 450 ms total). After this cutoff the last
/// incomplete reading is returned unchanged, so the caller preserves the Hub value and
/// never invents absence. This is the explicit final-observation cutoff: a file that is
/// still unreadable afterwards is an accepted limitation, not a reason to poll forever.
pub(super) const FINAL_READ_RETRY: Duration = Duration::from_millis(150);

/// Retry one final local observation until it yields a conclusive reading.
///
/// `is_conclusive` distinguishes a completed read (which may legitimately report absence)
/// from a torn or unsafe one. The last reading is returned unchanged when the cutoff is
/// reached, so a failure is never converted into a value.
pub(super) async fn observe_with_retry<T>(
    attempts: usize,
    delay: Duration,
    mut read: impl FnMut() -> T,
    is_conclusive: impl Fn(&T) -> bool,
) -> T {
    debug_assert!(attempts >= 1);
    let mut reading = read();
    for _ in 1..attempts {
        if is_conclusive(&reading) {
            break;
        }
        tokio::time::sleep(delay).await;
        reading = read();
    }
    reading
}

/// What the current local content requires with respect to reporting.
pub(super) enum PendingIntent<T> {
    /// A durable intent matches the current content: replay it under its persisted stamp.
    Replay(T),
    /// The Hub already holds exactly this content and nothing is pending.
    Confirmed,
    /// No matching intent (new content, or none yet): a fresh intent and stamp are needed.
    New,
}

/// Classify the current content against a record's durable pending/confirmed state.
///
/// A matching `pending` intent wins over `confirmed`: it may carry a newer stamp that the Hub
/// has not acknowledged yet, so replaying it is always safe. `confirmed` is only consulted
/// when nothing is pending.
pub(super) fn classify<T>(
    pending: Option<T>,
    matches: impl FnOnce(&T) -> bool,
    confirmed: bool,
) -> PendingIntent<T> {
    match pending {
        Some(pending) if matches(&pending) => PendingIntent::Replay(pending),
        None if confirmed => PendingIntent::Confirmed,
        _ => PendingIntent::New,
    }
}

/// A stamp strictly after everything already persisted for one report stream.
///
/// `last` is the highest stamp ever written and `pending` the stamp of the outstanding
/// intent; the larger of the two is the high-water mark. A clock regression still advances
/// past it, but `None` means the high-water mark is already `i64::MAX`, where no
/// representable newer value exists.
pub(super) fn next_stamp(last: Option<i64>, pending: Option<i64>) -> Option<i64> {
    let previous = last.unwrap_or(0).max(pending.unwrap_or(0));
    let next = previous.checked_add(1)?;
    Some(crate::now_ms().max(next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backwards_clock_still_advances_past_the_high_water_mark() {
        let future = crate::now_ms() + 60_000;
        assert_eq!(next_stamp(Some(future), None), Some(future + 1));
        assert_eq!(next_stamp(None, Some(future)), Some(future + 1));
        assert_eq!(
            next_stamp(Some(future), Some(future + 5)),
            Some(future + 6),
            "the pending intent is part of the high-water mark too"
        );
    }

    #[test]
    fn the_stamp_ceiling_is_reported_instead_of_repeating_a_duplicate() {
        assert_eq!(next_stamp(Some(i64::MAX), None), None);
        assert_eq!(next_stamp(None, Some(i64::MAX)), None);
    }

    #[tokio::test]
    async fn a_torn_final_reading_is_retried_until_it_is_conclusive() {
        use std::cell::Cell;

        let calls = Cell::new(0);
        let reading = observe_with_retry(
            FINAL_READ_ATTEMPTS,
            Duration::ZERO,
            || {
                calls.set(calls.get() + 1);
                (calls.get() >= 3).then_some("complete")
            },
            |reading: &Option<&str>| reading.is_some(),
        )
        .await;
        assert_eq!(reading, Some("complete"), "a later complete read is used");
        assert_eq!(calls.get(), 3);
    }

    #[tokio::test]
    async fn the_final_reading_cutoff_returns_the_last_failure_unchanged() {
        use std::cell::Cell;

        let calls = Cell::new(0);
        let reading = observe_with_retry(
            FINAL_READ_ATTEMPTS,
            Duration::ZERO,
            || {
                calls.set(calls.get() + 1);
                None::<&str>
            },
            |reading: &Option<&str>| reading.is_some(),
        )
        .await;
        assert_eq!(reading, None, "a failure is never converted into a value");
        assert_eq!(calls.get(), FINAL_READ_ATTEMPTS);
    }

    #[test]
    fn a_matching_pending_intent_replays_and_confirmed_content_sends_nothing() {
        assert!(matches!(
            classify(Some(7u8), |pending| *pending == 7, false),
            PendingIntent::Replay(7)
        ));
        assert!(matches!(
            classify(Some(7u8), |pending| *pending == 8, true),
            PendingIntent::New
        ));
        assert!(matches!(
            classify(None, |_: &u8| false, true),
            PendingIntent::Confirmed
        ));
        assert!(matches!(
            classify(None, |_: &u8| false, false),
            PendingIntent::New
        ));
    }
}
