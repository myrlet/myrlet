//! The Worker's existing bounded reconnect backoff: 500 ms initial, doubling to 10 s.

use std::time::Duration;

/// First delay before reconnecting after a lost session.
pub const INITIAL_BACKOFF: Duration = Duration::from_millis(500);
/// Upper bound on one reconnect delay.
pub const MAX_BACKOFF: Duration = Duration::from_secs(10);

/// One reconnect backoff sequence.
///
/// A cleanly lost session restarts the sequence; every attempt then returns its current
/// delay and doubles it up to [`MAX_BACKOFF`]. The caller still owns the sleep and the
/// shutdown race, so this type holds no timer and no state beyond the next delay.
#[derive(Debug, Clone)]
pub struct Backoff {
    current: Duration,
}

impl Backoff {
    pub fn new() -> Self {
        Self {
            current: INITIAL_BACKOFF,
        }
    }

    /// Restart at the initial delay after a cleanly lost session.
    pub fn reset(&mut self) {
        self.current = INITIAL_BACKOFF;
    }

    /// The delay for this attempt; the next call is longer, capped at [`MAX_BACKOFF`].
    pub fn next_delay(&mut self) -> Duration {
        let delay = self.current;
        self.current = (self.current * 2).min(MAX_BACKOFF);
        delay
    }
}

impl Default for Backoff {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sequence_starts_at_the_initial_delay_and_caps() {
        let mut backoff = Backoff::new();
        assert_eq!(backoff.next_delay(), INITIAL_BACKOFF);
        assert_eq!(backoff.next_delay(), Duration::from_secs(1));
        assert_eq!(backoff.next_delay(), Duration::from_secs(2));
        assert_eq!(backoff.next_delay(), Duration::from_secs(4));
        assert_eq!(backoff.next_delay(), Duration::from_secs(8));
        assert_eq!(backoff.next_delay(), MAX_BACKOFF);
        assert_eq!(backoff.next_delay(), MAX_BACKOFF);

        backoff.reset();
        assert_eq!(backoff.next_delay(), INITIAL_BACKOFF);
    }
}
