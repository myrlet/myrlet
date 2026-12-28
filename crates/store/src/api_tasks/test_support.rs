//! Test-support store helpers and query-plan diagnostic gates.

use protocol::{EligibilityDiagnostics, TaskEligibility, TaskId, WorkerId};

use crate::{reads, scoped, HubStore, StoreError};

impl HubStore {
    /// Query plan of the bounded related-page lookup.
    ///
    /// Test-only performance guard: see `scoped::explain_related_lookup`.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn explain_related_lookup(
        &self,
        worker_id: &WorkerId,
        task_id: &TaskId,
    ) -> Result<Vec<String>, StoreError> {
        let (worker_id, task_id) = (worker_id.clone(), task_id.clone());
        self.db
            .call(move |conn| scoped::explain_related_lookup(conn, &worker_id, &task_id))
            .await
    }

    /// Query plan of the assignment-authorization lookup.
    ///
    /// Test-only performance guard: see `scoped::explain_assignment_lookup`.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn explain_assignment_lookup(
        &self,
        worker_id: &WorkerId,
        task_id: &TaskId,
    ) -> Result<Vec<String>, StoreError> {
        let (worker_id, task_id) = (worker_id.clone(), task_id.clone());
        self.db
            .call(move |conn| scoped::explain_assignment_lookup(conn, &worker_id, &task_id))
            .await
    }

    /// Execute one SQL batch against the store connection.
    ///
    /// Test-support only: failure-injection tests use this to make a later query fail
    /// deterministically (for example by renaming a table the replay path reads).
    #[cfg(any(test, feature = "test-support"))]
    pub async fn execute_test_sql(&self, sql: String) -> Result<(), StoreError> {
        self.db
            .call(move |conn| {
                conn.execute_batch(&sql)?;
                Ok(())
            })
            .await
    }

    /// Claimability of one Task, used for diagnostic reads.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn task_eligibility(&self, task_id: TaskId) -> Result<TaskEligibility, StoreError> {
        self.db
            .call(move |conn| {
                let row = crate::task_row::load_task(conn, &task_id)?;
                reads::eligibility(conn, &row, EligibilityDiagnostics::default())
            })
            .await
    }
}
