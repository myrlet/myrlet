//! Durable pending-intent classification and monotonic observation stamps.
//!
//! Progress and Result reconciliation follow the same rules: replay an outstanding intent
//! byte-identically, send nothing when the Hub already holds the current content, and
//! otherwise build a fresh intent under a stamp strictly after every persisted one. Keeping
//! one implementation here means those rules cannot drift apart between the two paths.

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
