//! Per-name async gates for Inbox answers and per-Worker connection fences.

use super::*;

impl HubState {
    /// Serialize answer and withdrawal mutations for one Inbox message without holding a
    /// global lock across a relay wait. Dead weak entries are pruned on each call.
    pub(crate) async fn inbox_gate(&self, message_id: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let name = format!("message:{message_id}");
        self.inbox_named_gate(&name).await
    }

    /// Serialize one Space Chat create preflight -> Append -> record path by
    /// `(caller, Idempotency-Key)` so a conflicting key reuse is rejected before any Append
    /// is sent.
    pub(crate) async fn space_message_idempotency_gate(
        &self,
        caller: &str,
        key: &str,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        let name = format!("space_message:{caller}:{key}");
        self.inbox_named_gate(&name).await
    }

    /// Serialize the full answer preflight -> Append -> record path by
    /// `(caller, operation, Idempotency-Key)` so a conflicting key reuse is rejected before
    /// any Append is sent, even across different Inbox messages. This is always acquired
    /// before [`Self::inbox_gate`] to keep lock ordering acyclic.
    pub(crate) async fn inbox_idempotency_gate(
        &self,
        caller: &str,
        key: &str,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        let name = format!("answer:{caller}:{key}");
        self.inbox_named_gate(&name).await
    }

    async fn inbox_named_gate(&self, name: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let gate = {
            let mut gates = self
                .inbox_gates
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            gates.retain(|_, gate| gate.strong_count() > 0);
            if let Some(gate) = gates.get(name).and_then(Weak::upgrade) {
                gate
            } else {
                let gate = Arc::new(AsyncMutex::new(()));
                gates.insert(name.to_owned(), Arc::downgrade(&gate));
                gate
            }
        };
        gate.lock_owned().await
    }

    /// The per-Worker serialization fence. The returned guard must enclose both the
    /// current-connection re-check and the Hub mutation it guards; a long unrelated await
    /// must never be held under it.
    pub(crate) async fn fence(&self, worker_id: &WorkerId) -> tokio::sync::OwnedMutexGuard<()> {
        let fence = {
            let mut fences = self.fences.lock().unwrap_or_else(PoisonError::into_inner);
            fences.retain(|_, fence| fence.strong_count() > 0);
            if let Some(fence) = fences.get(worker_id).and_then(Weak::upgrade) {
                fence
            } else {
                let fence = Arc::new(AsyncMutex::new(()));
                fences.insert(worker_id.clone(), Arc::downgrade(&fence));
                fence
            }
        };
        fence.lock_owned().await
    }
}
