//! One-way Round boundary publication from the serialized driver to Activity.

use std::sync::{Mutex, PoisonError};

use protocol::TaskId;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

use super::checkpoint::ActivityRoundCollector;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RoundBoundaryUpdate {
    Begin(ActivityRoundCollector),
    Settle {
        task_id: TaskId,
        round_number: u32,
        end_offset: u64,
    },
}

/// One-way boundary publication from the driver to Activity.
///
/// The driver only pushes immutable updates into a lock-free unbounded channel; it never takes
/// a lock or waits for Activity. The receive-side mutex is touched only when the Activity
/// tailer drains queued updates, so a slow or failed Activity poll cannot block `begin`/`settle`.
/// Durable recovery reads the same boundary offsets from the Task's lifecycle Round record
/// instead of depending on Activity uploads.
#[derive(Debug)]
pub struct RoundBoundaryStore {
    updates: UnboundedSender<RoundBoundaryUpdate>,
    pub(super) received: Mutex<UnboundedReceiver<RoundBoundaryUpdate>>,
}

impl RoundBoundaryStore {
    pub fn new() -> Self {
        let (updates, received) = mpsc::unbounded_channel();
        Self {
            updates,
            received: Mutex::new(received),
        }
    }

    /// Bind one immutable collector for a Round at its observed start offset.
    pub fn begin(&self, task_id: TaskId, round_number: u32, start_offset: u64) {
        if round_number == 0 {
            return;
        }
        let _ = self
            .updates
            .send(RoundBoundaryUpdate::Begin(ActivityRoundCollector {
                task_id,
                round_number,
                start_offset,
                end_offset: None,
            }));
    }

    /// Close an existing collector at the Round's observed settlement offset.
    pub fn settle(&self, task_id: &TaskId, round_number: u32, end_offset: u64) {
        let _ = self.updates.send(RoundBoundaryUpdate::Settle {
            task_id: task_id.clone(),
            round_number,
            end_offset,
        });
    }

    /// Drain queued updates without touching any lock the driver uses.
    pub(super) fn drain_updates(&self) -> Vec<RoundBoundaryUpdate> {
        let mut received = self.received.lock().unwrap_or_else(PoisonError::into_inner);
        let mut updates = Vec::new();
        while let Ok(update) = received.try_recv() {
            updates.push(update);
        }
        updates
    }
}

impl Default for RoundBoundaryStore {
    fn default() -> Self {
        Self::new()
    }
}
