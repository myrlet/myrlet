//! Connectivity, live-control freshness, and heartbeat snapshots.

use super::*;

impl HubState {
    /// Live Worker IDs, used to derive connectivity.
    pub fn online_map(&self) -> HashSet<WorkerId> {
        self.connections
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .cloned()
            .collect()
    }

    /// Every `(workerId, taskId)` association a *current* connection reports as still holding
    /// a usable interactive execution. This is freshness data for read projections; it is
    /// never a status and never drives a business transition. A live ID reported for another
    /// Worker never makes a foreign Task controllable.
    pub fn live_controls(&self) -> HashSet<(WorkerId, TaskId)> {
        let mut live = HashSet::new();
        for (worker_id, task_ids) in self.live_controls_by_worker() {
            live.extend(
                task_ids
                    .into_iter()
                    .map(|task_id| (worker_id.clone(), task_id)),
            );
        }
        live
    }

    pub(crate) fn live_controls_by_worker(&self) -> HashMap<WorkerId, HashSet<TaskId>> {
        let connections = self
            .connections
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let presence = self
            .live_presence
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let mut live = HashMap::new();
        for (worker_id, sample) in presence.iter() {
            let current = connections
                .get(worker_id)
                .is_some_and(|live| live.connection_id == sample.connection_id);
            if current && !sample.live_task_ids.is_empty() {
                live.insert(
                    worker_id.clone(),
                    sample.live_task_ids.iter().cloned().collect(),
                );
            }
        }
        live
    }

    /// Whether the Worker's *current* connection proves a live interactive control channel
    /// for `task_id`. A superseded or removed connection never proves it.
    #[cfg(test)]
    pub(super) fn proves_live_control(&self, worker_id: &WorkerId, task_id: &TaskId) -> bool {
        let connections = self
            .connections
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let presence = self
            .live_presence
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        match (connections.get(worker_id), presence.get(worker_id)) {
            (Some(live), Some(sample)) if live.connection_id == sample.connection_id => {
                sample.live_task_ids.contains(task_id)
            }
            _ => false,
        }
    }

    /// Whether `worker_id` holds a live connection.
    pub fn is_online(&self, worker_id: &WorkerId) -> bool {
        self.connections
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(worker_id)
    }

    /// The `connection_id` of a Worker's current connection, when it is online.
    pub fn current_connection(&self, worker_id: &WorkerId) -> Option<String> {
        self.connections
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(worker_id)
            .map(|live| live.connection_id.clone())
    }

    /// Whether `connection_id` is the Worker's current connection token.
    pub fn is_current_connection(&self, worker_id: &WorkerId, connection_id: &str) -> bool {
        self.current_connection(worker_id)
            .is_some_and(|current| current == connection_id)
    }

    /// Queue overflow and shutdown can disconnect a Worker even while a heartbeat
    /// holds its async fence. Serialize both snapshots with connection cleanup.
    pub(crate) fn record_heartbeat(
        &self,
        worker_id: &WorkerId,
        connection_id: &str,
        live_task_ids: Vec<TaskId>,
        metrics: Option<protocol::WorkerMetricSample>,
        now: i64,
    ) -> bool {
        let connections = self
            .connections
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        if !connections
            .get(worker_id)
            .is_some_and(|live| live.connection_id == connection_id)
        {
            return false;
        }
        self.set_live_presence(worker_id, connection_id, Some(live_task_ids));
        if let Some(sample) = metrics {
            self.metrics.record(worker_id.clone(), sample, now);
        }
        true
    }

    /// Replace one connection's live-presence set. `None` drops it (connection lost,
    /// replaced, or a heartbeat the Worker stopped reporting). A `Some` value proves the
    /// Worker still holds a usable interactive execution for each named Task.
    pub fn set_live_presence(
        &self,
        worker_id: &WorkerId,
        connection_id: &str,
        live_task_ids: Option<Vec<TaskId>>,
    ) {
        let mut guard = self
            .live_presence
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        match live_task_ids {
            Some(live_task_ids) => {
                guard.insert(
                    worker_id.clone(),
                    ConnectionPresence {
                        connection_id: connection_id.to_owned(),
                        live_task_ids,
                    },
                );
            }
            None => {
                // Only remove the exact connection's entry, never a replacement's.
                if guard
                    .get(worker_id)
                    .is_some_and(|sample| sample.connection_id == connection_id)
                {
                    guard.remove(worker_id);
                }
            }
        }
    }

    /// Whether the named Task currently has a proven live interactive execution on the
    /// Worker's current connection. A superseded connection's presence is never returned.
    pub fn has_live_control(
        &self,
        worker_id: &WorkerId,
        connection_id: &str,
        task_id: &TaskId,
    ) -> bool {
        let guard = self
            .live_presence
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        guard.get(worker_id).is_some_and(|sample| {
            sample.connection_id == connection_id && sample.live_task_ids.contains(task_id)
        })
    }
}
