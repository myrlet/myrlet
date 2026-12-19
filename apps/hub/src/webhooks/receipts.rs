//! Bounded in-memory recent outbound webhook delivery receipts (`webhooks.md`).

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use protocol::{WebhookDeliveryListResponse, WebhookDeliveryReceipt};

/// Most recent completed delivery receipts retained in memory, across all webhooks.
pub const RECENT_DELIVERIES_LIMIT: usize = 50;

/// Fixed-size completion-ordered ring of delivery receipts.
pub(crate) struct ReceiptLog {
    entries: Mutex<VecDeque<WebhookDeliveryReceipt>>,
}

impl ReceiptLog {
    pub(crate) fn new() -> Self {
        Self {
            entries: Mutex::new(VecDeque::with_capacity(RECENT_DELIVERIES_LIMIT)),
        }
    }

    /// Append one completed receipt, evicting the oldest when the ring is full.
    pub(crate) fn record(&self, receipt: WebhookDeliveryReceipt) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if entries.len() >= RECENT_DELIVERIES_LIMIT {
            entries.pop_front();
        }
        entries.push_back(receipt);
    }

    /// A newest-first snapshot of the retained receipts.
    pub(crate) fn list(&self) -> WebhookDeliveryListResponse {
        let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        WebhookDeliveryListResponse {
            deliveries: entries.iter().rev().cloned().collect(),
        }
    }
}
