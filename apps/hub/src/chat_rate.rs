//! Lightweight in-memory anti-ping-pong guard for task-to-task Space Chat mentions.
//! Nothing is persisted; a Hub restart clears the guard.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, PoisonError};

use protocol::{TaskId, CHAT_MENTION_WINDOW_MS, MAX_CHAT_MENTIONS_PER_PAIR_WINDOW};

type PairKey = (TaskId, TaskId);

#[derive(Default)]
pub(crate) struct ChatRateLimiter {
    hits: Mutex<HashMap<PairKey, VecDeque<i64>>>,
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
        let mut hits = self.hits.lock().unwrap_or_else(PoisonError::into_inner);
        let queue = hits.entry(key).or_default();
        while queue.front().is_some_and(|at| *at <= window_start) {
            queue.pop_front();
        }
        if queue.len() >= MAX_CHAT_MENTIONS_PER_PAIR_WINDOW {
            return false;
        }
        queue.push_back(now_ms);
        if hits.len() > 1024 {
            hits.retain(|_, queue| queue.back().is_some_and(|at| *at > window_start));
        }
        true
    }
}
