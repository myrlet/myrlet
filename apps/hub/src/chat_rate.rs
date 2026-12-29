//! Lightweight in-memory anti-ping-pong guard for task-to-task Space Chat mentions.
//! Nothing is persisted; a Hub restart clears the guard.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Mutex, PoisonError};

use protocol::{TaskId, CHAT_MENTION_WINDOW_MS, MAX_CHAT_MENTIONS_PER_PAIR_WINDOW};

type PairKey = (TaskId, TaskId);

const MAX_ACTIVE_PAIRS: usize = 1024;

#[derive(Default)]
pub(crate) struct ChatRateLimiter {
    hits: Mutex<RateState>,
}

#[derive(Default)]
struct RateState {
    pairs: HashMap<PairKey, PairHits>,
    recency: BTreeMap<(i64, u64), PairKey>,
    next_order: u64,
}

struct PairHits {
    timestamps: VecDeque<i64>,
    recency_key: (i64, u64),
}

impl RateState {
    fn expire_pairs(&mut self, window_start: i64) {
        while let Some((&recency_key, _)) = self.recency.first_key_value() {
            if recency_key.0 > window_start {
                break;
            }
            let (_, key) = self.recency.pop_first().expect("first key exists");
            self.pairs.remove(&key);
        }
    }

    fn evict_oldest(&mut self) {
        if let Some((_, key)) = self.recency.pop_first() {
            self.pairs.remove(&key);
        }
    }
}

impl ChatRateLimiter {
    /// Whether one task-to-task mention may be delivered now. The key is the unordered
    /// Task pair so rapid mutual mentions share one budget.
    pub(crate) fn allow_task_mention(&self, sender: &TaskId, target: &TaskId, now_ms: i64) -> bool {
        let key = if sender <= target {
            (sender.clone(), target.clone())
        } else {
            (target.clone(), sender.clone())
        };
        let window_start = now_ms.saturating_sub(CHAT_MENTION_WINDOW_MS);
        let mut state = self.hits.lock().unwrap_or_else(PoisonError::into_inner);
        state.expire_pairs(window_start);
        let existing_recency_key = if let Some(pair) = state.pairs.get_mut(&key) {
            while pair
                .timestamps
                .front()
                .is_some_and(|at| *at <= window_start)
            {
                pair.timestamps.pop_front();
            }
            if pair.timestamps.len() >= MAX_CHAT_MENTIONS_PER_PAIR_WINDOW {
                return false;
            }
            Some(pair.recency_key)
        } else {
            None
        };
        if existing_recency_key.is_none() && state.pairs.len() >= MAX_ACTIVE_PAIRS {
            state.evict_oldest();
        }
        let recency_key = (now_ms, state.next_order);
        state.next_order += 1;
        if let Some(old_key) = existing_recency_key {
            state.recency.remove(&old_key);
        }
        let pair = state.pairs.entry(key.clone()).or_insert_with(|| PairHits {
            timestamps: VecDeque::with_capacity(MAX_CHAT_MENTIONS_PER_PAIR_WINDOW),
            recency_key,
        });
        pair.timestamps.push_back(now_ms);
        pair.recency_key = recency_key;
        state.recency.insert(recency_key, key);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task_id(value: u16) -> TaskId {
        const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
        let mut raw = [b'0'; 16];
        let mut value = value;
        for byte in raw.iter_mut().rev() {
            *byte = ALPHABET[usize::from(value & 0x1f)];
            value >>= 5;
        }
        TaskId::new(std::str::from_utf8(&raw).unwrap()).unwrap()
    }

    #[test]
    fn active_pair_cap_is_hard() {
        let limiter = ChatRateLimiter::default();
        let now_ms = 100_000;
        let sender = task_id(0);

        for target in 1..=1_025 {
            assert!(limiter.allow_task_mention(&sender, &task_id(target), now_ms));
        }

        {
            let state = limiter.hits.lock().unwrap_or_else(PoisonError::into_inner);
            assert_eq!(state.pairs.len(), MAX_ACTIVE_PAIRS);
            assert_eq!(state.recency.len(), MAX_ACTIVE_PAIRS);
            assert!(!state.pairs.contains_key(&(sender.clone(), task_id(1))));
            assert!(state.pairs.contains_key(&(sender.clone(), task_id(1_025))));
        }

        assert!(limiter.allow_task_mention(&sender, &task_id(1), now_ms + CHAT_MENTION_WINDOW_MS));
        let state = limiter.hits.lock().unwrap_or_else(PoisonError::into_inner);
        assert_eq!(state.pairs.len(), 1);
        assert!(state.pairs.contains_key(&(sender, task_id(1))));
    }

    #[test]
    fn unordered_pair_shares_five_hits_until_the_exact_window_boundary() {
        let limiter = ChatRateLimiter::default();
        let first = task_id(1);
        let second = task_id(2);
        let now_ms = 100_000;

        for index in 0..MAX_CHAT_MENTIONS_PER_PAIR_WINDOW {
            let (sender, target) = if index % 2 == 0 {
                (&first, &second)
            } else {
                (&second, &first)
            };
            assert!(
                limiter.allow_task_mention(sender, target, now_ms),
                "hit {index} should be allowed"
            );
        }

        assert!(!limiter.allow_task_mention(&second, &first, now_ms + CHAT_MENTION_WINDOW_MS - 1));
        assert!(limiter.allow_task_mention(&first, &second, now_ms + CHAT_MENTION_WINDOW_MS));
    }
}
