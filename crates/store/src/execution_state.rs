//! Live manual execution observations: the heartbeat sample's Task filter
//! (`worker-protocol.md#live-execution-observation`).
//!
//! The observation is connection-local and ephemeral. This module only answers whether an
//! entry names a Task the reporting Worker currently holds `dispatched` under the `manual`
//! completion policy; it never stores the sample.

use rusqlite::{params, Connection, OptionalExtension};

use protocol::{CompletionPolicy, ExecutionStateSample, TaskDefinition, TaskId, WorkerId};

use crate::error::StoreError;

/// The bounded number of execution-state entries one heartbeat may carry.
pub const MAX_EXECUTION_STATES_PER_HEARTBEAT: usize = 256;

/// Keep only the samples naming a Task this Worker currently holds `dispatched` with the
/// `manual` completion policy.
///
/// The observation is only ever accepted from the current connection for the Worker's own
/// matching Tasks, so an outdated, foreign, or non-manual Task is silently dropped rather
/// than refusing the heartbeat that also refreshes the lease.
pub fn filter_manual_execution_states(
    conn: &rusqlite::Connection,
    worker_id: &WorkerId,
    samples: Vec<ExecutionStateSample>,
) -> Result<Vec<ExecutionStateSample>, StoreError> {
    if samples.is_empty() {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT definition_json FROM tasks \
         WHERE id = ?1 AND claimed_worker_id = ?2 AND status = 'dispatched'",
    )?;
    let mut kept = Vec::new();
    for sample in samples {
        let definition_json: Option<String> = stmt
            .query_row(
                params![sample.task_id.as_str(), worker_id.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(definition_json) = definition_json else {
            continue;
        };
        let definition: TaskDefinition = serde_json::from_str(&definition_json)?;
        if definition.execution.completion_policy == CompletionPolicy::Manual {
            kept.push(sample);
        }
    }
    Ok(kept)
}

/// The Worker currently claiming `task_id` while it is `dispatched`, when the Task is
/// claimed at all. Its current connection token is resolved in Hub memory; this keeps the
/// read path from loading the whole Task record.
pub fn dispatched_worker(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Option<WorkerId>, StoreError> {
    let worker: Option<String> = conn
        .query_row(
            "SELECT claimed_worker_id FROM tasks WHERE id = ?1 AND status = 'dispatched'",
            params![task_id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(worker.map(WorkerId::new))
}

/// Validate and filter one heartbeat's execution-state array.
///
/// Every heartbeat replaces the connection-local sample, so an entry the Worker stops
/// reporting (or an empty array) clears it. Rejects an oversized array outright (so it never
/// extends the lease); otherwise returns the entries naming the Worker's own dispatched
/// manual Tasks.
pub fn validate_execution_states(
    conn: &Connection,
    worker_id: &WorkerId,
    samples: Vec<ExecutionStateSample>,
) -> Result<Vec<ExecutionStateSample>, StoreError> {
    if samples.len() > MAX_EXECUTION_STATES_PER_HEARTBEAT {
        return Err(ExecutionStateError::TooMany {
            reported: samples.len(),
        }
        .into());
    }
    filter_manual_execution_states(conn, worker_id, samples)
}

impl From<ExecutionStateError> for StoreError {
    fn from(error: ExecutionStateError) -> Self {
        StoreError::invalid(error.to_string())
    }
}

/// Why a heartbeat's execution-state array could not be accepted.
#[derive(Debug, thiserror::Error)]
pub enum ExecutionStateError {
    #[error(
        "executionStates carries {reported} entries, maximum is {MAX_EXECUTION_STATES_PER_HEARTBEAT}"
    )]
    TooMany { reported: usize },
}
