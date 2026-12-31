//! Current Worker sessions: install, removal, outbound send, and shutdown.

use super::*;

impl HubState {
    /// Install the newest session for a Worker; the superseded session is dropped (fenced).
    ///
    /// The install is serialized by the per-Worker fence, so no in-flight frame on the old
    /// session can observe "current" and then mutate after this replacement commits.
    pub async fn register_connection(&self, worker_id: WorkerId, live: LiveWorker) {
        let _fence = self.fence(&worker_id).await;
        self.install_connection(worker_id, live);
    }

    /// Install a session for a Worker; the caller must already hold the per-Worker fence.
    ///
    /// A handshake uses this after re-authenticating and storing the reported inventory
    /// inside the same fence, so inventory and current connection always come from one
    /// session and a rotate/revoke that committed first is observed before admission.
    pub(crate) fn install_connection(&self, worker_id: WorkerId, live: LiveWorker) -> bool {
        let mut guard = self
            .connections
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        // A handshake can finish after shutdown has drained the map. Check under
        // the same write lock so it is either included in that drain or refused.
        if self.is_shutting_down() {
            return false;
        }
        let registered = !guard.contains_key(&worker_id);
        let replaced = guard.insert(worker_id.clone(), live);
        if let Some(replaced) = replaced {
            self.cleanup_connection(&worker_id, &replaced, false);
        }
        // Presence changed only when this Worker went from offline to online; a replacement
        // keeps it online, so it does not flood a presence invalidation.
        if registered {
            self.publish_presence(&worker_id, true);
        }
        true
    }

    /// Finish one already-removed connection's cleanup while the caller holds the connections
    /// write lock. That serializes this old session's cleanup with any replacement install, so
    /// its presence/metrics cleanup can never touch a newer connection.
    fn cleanup_connection(&self, worker_id: &WorkerId, removed: &LiveWorker, offline: bool) {
        self.connection_ended.notify_waiters();
        self.control
            .connection_ended(worker_id, &removed.connection_id);
        self.set_live_presence(worker_id, &removed.connection_id, None);
        self.metrics.forget(worker_id);
        if offline {
            self.publish_presence(worker_id, false);
        }
    }

    /// Publish one presence invalidation. It is a hint to refresh fleet and Task detail; the
    /// payload carries only connectivity and proves nothing about execution.
    fn publish_presence(&self, worker_id: &WorkerId, online: bool) {
        let now_ms = now_ms();
        self.events.publish(HubEventEnvelope {
            kind: EVENT_WORKER_PRESENCE.to_owned(),
            created_at_ms: now_ms,
            payload: serde_json::json!({
                "workerId": worker_id.as_str(),
                "online": online,
            }),
        });
        // A graceful Hub shutdown disconnects every online Worker; that planned loss of
        // presence is not the worker.offline anomaly an operator wants to page on.
        if !online && !self.is_shutting_down() {
            self.notify(EventOccurrence::worker_offline(worker_id.clone(), now_ms));
        }
    }

    /// Run `f` while holding the per-Worker fence and confirming `connection_id` is still
    /// the Worker's current connection. `None` means a newer connection was installed.
    ///
    /// This is the one fence entry shared by Worker HTTP writes and state-mutating WSS
    /// frames: the current-connection re-check and the mutation are one critical section
    /// with `register_connection`, so a superseded session can never commit.
    pub async fn fenced<T, F, Fut>(
        &self,
        worker_id: &WorkerId,
        connection_id: &str,
        mutate: F,
    ) -> Option<T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = T>,
    {
        let _fence = self.fence(worker_id).await;
        if !self.is_current_connection(worker_id, connection_id) {
            return None;
        }
        Some(mutate().await)
    }

    /// Remove a session only while it is still the Worker's current one.
    ///
    /// Live control requests queued on that session settle either way: the session ended.
    pub fn unregister_connection(&self, worker_id: &WorkerId, connection_id: &str) {
        let mut guard = self
            .connections
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if !guard
            .get(worker_id)
            .is_some_and(|live| live.connection_id == connection_id)
        {
            // A replacement owns the Worker now; dropping this departed session must never
            // publish an offline hint or clear a replacement's presence or metrics.
            return;
        }
        let Some(removed) = guard.remove(worker_id) else {
            return;
        };
        self.cleanup_connection(worker_id, &removed, true);
    }

    /// Drop a Worker's session so its WSS loop closes cleanly.
    pub fn disconnect_worker(&self, worker_id: &WorkerId) {
        let mut guard = self
            .connections
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(removed) = guard.remove(worker_id) {
            self.cleanup_connection(worker_id, &removed, true);
        }
    }

    /// Queue one frame for the Worker's current connection; `false` means no bytes were sent.
    pub fn send_to_worker(&self, worker_id: &WorkerId, frame: String) -> bool {
        let guard = self
            .connections
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        match guard.get(worker_id) {
            Some(live) => live.tx.try_send(frame.into()).is_ok(),
            None => false,
        }
    }

    /// Queue one frame for the Worker's current connection, forcing a reconnect when its
    /// outbound queue is full.
    ///
    /// The lookup, the `try_send`, and (when the queue is full) the removal of that exact
    /// live entry happen under one write of the connection map, so a concurrent replacement
    /// can never be the entry removed. Dropping the entry ends the stale session, and the
    /// reconnecting Worker's `worker.hello` replay redelivers the durable state the frame
    /// represented. `false` means the frame was not queued: the Worker is offline or its
    /// connection was just forced to reconnect.
    pub fn send_or_reconnect(&self, worker_id: &WorkerId, frame: String) -> bool {
        let mut guard = self
            .connections
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(live) = guard.get(worker_id) else {
            return false;
        };
        if live.tx.try_send(frame.into()).is_ok() {
            return true;
        }
        if let Some(removed) = guard.remove(worker_id) {
            self.cleanup_connection(worker_id, &removed, true);
        }
        false
    }

    /// Register one live control request and queue its frame on the Worker's current
    /// connection only. The connection is read, the entry registered and the frame queued
    /// under one read of the connection map, so a replacement installed afterwards always
    /// settles this entry. A frame that cannot be queued answers `unavailable`: nothing
    /// was sent.
    pub(crate) fn queue_control(
        &self,
        worker_id: &WorkerId,
        request: &TaskControlPayload,
        message_id: &str,
        frame: String,
    ) -> Result<ControlWaiter, ControlAnswer> {
        let offline =
            || ControlAnswer::bare(ControlOutcome::Unavailable, ControlReason::WorkerOffline);
        let guard = self
            .connections
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(live) = guard.get(worker_id) else {
            return Err(offline());
        };
        self.control.submit(
            worker_id,
            &live.connection_id,
            live.tx.clone(),
            request,
            message_id,
            frame,
        )
    }

    /// Refuse new mutations, stop the background loops and close SSE and WSS sessions.
    pub fn begin_shutdown(&self) {
        self.shutdown.send_replace(true);
        self.wakeup_notify.notify_one();
        let mut connections = self
            .connections
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        for (worker_id, live) in connections.drain() {
            self.cleanup_connection(&worker_id, &live, true);
        }
    }

    /// A signal that fires once [`HubState::begin_shutdown`] has been called.
    pub fn shutdown_signal(&self) -> watch::Receiver<bool> {
        self.shutdown.subscribe()
    }

    /// Whether the Hub has stopped admitting new mutations.
    pub fn is_shutting_down(&self) -> bool {
        *self.shutdown.borrow()
    }
}
