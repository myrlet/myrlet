//! Scheduling hints: claimable queued Task IDs for one Worker and lifecycle lookups.
//!
//! The claimable methods inspect the stored Worker trust row and inventory directly instead
//! of building a full Snapshot projection (which would also query the capability catalog and
//! count active claims only to discard both). The loaded row is reused by the queued scan.

use std::collections::HashSet;

use protocol::{TaskId, WorkerId};

use crate::{reads, HubStore, StoreError};

impl HubStore {
    /// Oldest claimable Task IDs for one Worker's latest inventory.
    pub async fn claimable_for_worker(
        &self,
        worker_id: WorkerId,
        limit: usize,
        online_map: HashSet<WorkerId>,
    ) -> Result<Vec<TaskId>, StoreError> {
        // Claimability is determined by stored trust and inventory, never live connectivity.
        let _ = online_map;
        self.db
            .call(move |conn| {
                let worker = crate::workers::load_worker(conn, &worker_id)?;
                let inventory = worker.inventory()?;
                if !worker.may_claim() {
                    return Ok(Vec::new());
                }
                Ok(
                    reads::claimable_for_worker_row(
                        conn,
                        &worker,
                        inventory.as_ref(),
                        None,
                        limit,
                    )?
                    .tasks,
                )
            })
            .await
    }

    /// Current claim lifecycle position and open Round for one Worker's claimed Task.
    pub async fn claim_lifecycle_state(
        &self,
        worker_id: WorkerId,
        task_id: TaskId,
    ) -> Result<crate::lifecycle::ClaimLifecycleState, StoreError> {
        self.db
            .call(move |conn| crate::lifecycle::claim_lifecycle_state(conn, &worker_id, &task_id))
            .await
    }

    /// One page of claimable Task IDs for one Worker's latest inventory, strictly after
    /// `after`, with the cursor to continue from.
    pub async fn claimable_for_worker_page(
        &self,
        worker_id: WorkerId,
        after: Option<reads::QueuedCursor>,
        limit: usize,
        online_map: HashSet<WorkerId>,
    ) -> Result<reads::ClaimablePage, StoreError> {
        // Claimability is determined by stored trust and inventory, never live connectivity.
        let _ = online_map;
        self.db
            .call(move |conn| {
                let worker = crate::workers::load_worker(conn, &worker_id)?;
                let inventory = worker.inventory()?;
                if !worker.may_claim() {
                    return Ok(reads::ClaimablePage::default());
                }
                reads::claimable_for_worker_row(
                    conn,
                    &worker,
                    inventory.as_ref(),
                    after.as_ref(),
                    limit,
                )
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HubStore;

    #[tokio::test]
    async fn claimable_hints_use_stored_trust_and_inventory_without_a_snapshot_projection() {
        let store = HubStore::open_in_memory().unwrap();
        let worker = WorkerId::new("0000000000000001").unwrap();
        let task = TaskId::new("0000000000000002").unwrap();
        // Claimability reads only stored trust and inventory. Renaming the capability
        // catalog would break the former inventory::get_worker Snapshot projection.
        store
            .execute_test_sql("ALTER TABLE capabilities RENAME TO capabilities_offline".to_string())
            .await
            .unwrap();
        store
            .execute_test_sql(
                "INSERT INTO workers (worker_id, token_sha256, revoked, approval, permission_tier, \
                 draining, inventory_json, created_at_ms) \
                 VALUES ('0000000000000001', 'hash', 0, 'approved', 'worker', 0, \
                 '{\"slots\":1,\"capabilities\":[],\"executors\":[{\"kind\":\"claude\",\"models\":[]}]}', 0); \
                 INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
                 status, created_at_ms, updated_at_ms) \
                 VALUES ('0000000000000002', '0000000000000002', 1, 'general', 'queued', \
                 '{\"title\":\"queued\",\"prompt\":\"p\"}', 'queued', 0, 0);"
                    .to_string(),
            )
            .await
            .unwrap();

        let page = store
            .claimable_for_worker(worker.clone(), 10, HashSet::new())
            .await
            .unwrap();
        assert_eq!(page, vec![task.clone()]);

        let page = store
            .claimable_for_worker_page(worker, None, 10, HashSet::new())
            .await
            .unwrap();
        assert_eq!(page.tasks, vec![task]);
        assert_eq!(page.next, None);
    }
}
