//! Fixed-capacity recent-key window for completed or already-seen Activity correlation IDs.

use std::collections::{HashSet, VecDeque};

/// Completed correlation keys remembered per parser or background reconciler.
pub(crate) const RECENT_KEY_CAPACITY: usize = 256;

/// FIFO window of completed keys.
///
/// Active/open keys stay in their parser's active map and are never offered to this window, so
/// a burst of completed calls cannot evict them. Once a key enters the window it remains
/// available for duplicate and late-update suppression until enough newer completed keys push
/// it out in FIFO order.
#[derive(Debug, Default)]
pub(crate) struct RecentKeys {
    order: VecDeque<String>,
    membership: HashSet<String>,
}

impl RecentKeys {
    pub(crate) fn contains(&self, key: &str) -> bool {
        self.membership.contains(key)
    }

    pub(crate) fn at_capacity(&self) -> bool {
        self.order.len() >= RECENT_KEY_CAPACITY
    }

    /// Remember `key`, returning the oldest evicted key when this insertion exceeds capacity.
    /// A duplicate keeps its original FIFO position.
    pub(crate) fn remember(&mut self, key: String) -> Option<String> {
        if !self.membership.insert(key.clone()) {
            return None;
        }
        self.order.push_back(key);
        if self.order.len() <= RECENT_KEY_CAPACITY {
            return None;
        }
        let evicted = self.order.pop_front()?;
        self.membership.remove(&evicted);
        Some(evicted)
    }

    pub(crate) fn remove(&mut self, key: &str) {
        if self.membership.remove(key) {
            self.order.retain(|stored| stored != key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completed_keys_evict_in_fifo_order_without_refreshing_duplicates() {
        let mut keys = RecentKeys::default();
        for index in 0..RECENT_KEY_CAPACITY {
            assert_eq!(keys.remember(format!("k{index}")), None);
        }
        assert!(keys.at_capacity());
        assert_eq!(
            keys.remember("k0".to_owned()),
            None,
            "an existing key is not duplicated or refreshed"
        );
        assert_eq!(
            keys.remember(format!("k{RECENT_KEY_CAPACITY}")),
            Some("k0".to_owned())
        );
        assert!(!keys.contains("k0"));
        assert!(keys.contains("k1"));
        assert!(keys.contains(&format!("k{RECENT_KEY_CAPACITY}")));
    }

    #[test]
    fn removing_a_key_releases_both_membership_and_order() {
        let mut keys = RecentKeys::default();
        keys.remember("a".to_owned());
        keys.remember("b".to_owned());
        keys.remove("a");
        assert!(!keys.contains("a"));
        assert!(keys.contains("b"));
        keys.remember("a".to_owned());
        assert!(keys.contains("a"));
    }
}
