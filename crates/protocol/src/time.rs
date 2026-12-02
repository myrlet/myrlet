//! Wall-clock timestamps shared by the Hub and Worker binaries.

use std::time::{SystemTime, UNIX_EPOCH};

/// Current Unix time in milliseconds.
///
/// A time before the Unix epoch reads as `0`, and a value beyond `i64::MAX`
/// saturates rather than wrapping or falling back to an arbitrary instant.
pub fn now_ms() -> i64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    saturating_millis(millis)
}

fn saturating_millis(millis: u128) -> i64 {
    i64::try_from(millis).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shared conversion saturates at `i64::MAX` instead of wrapping or returning zero.
    #[test]
    fn milliseconds_saturate_at_the_wire_boundary() {
        assert_eq!(saturating_millis(0), 0);
        assert_eq!(saturating_millis(i64::MAX as u128), i64::MAX);
        assert_eq!(saturating_millis(i64::MAX as u128 + 1), i64::MAX);
        assert_eq!(saturating_millis(u128::MAX), i64::MAX);
    }

    /// The live clock is non-negative on every supported platform.
    #[test]
    fn the_shared_clock_is_non_negative() {
        assert!(now_ms() >= 0);
    }
}
