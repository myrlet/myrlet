//! Durable per-Task record and the state transitions it permits.
//!
//! The record is **versioned** (`storage.md#worker-per-task-directory-and-taskjson`): a
//! record written by any other layout is rejected instead of guessed at. It carries the
//! ordered durable lifecycle queue (`lifecycle`), the Task-local Round facts, the pending
//! Task Result intent, the backend cancel answer, the per-Round Progress state, and the
//! Activity checkpoint.
//!
//! The record is split by responsibility: [`pending`] holds durable report intents and
//! Deliverable staging entries, [`lifecycle`] owns the ordered lifecycle queue, [`round`]
//! holds Task-local Round and Progress reconciliation facts, [`task`] defines the record
//! itself and its path/accessor helpers, and [`state`] owns the lifecycle and retention state
//! transitions.

mod lifecycle;
mod pending;
mod round;
mod state;
mod task;

pub use lifecycle::LifecycleQueue;
pub use pending::{
    CancelReport, FinishState, PendingArtifact, PendingLink, PendingProgress, PendingResult,
};
pub use round::{LocalRound, RoundProgress};
pub use task::LocalTaskRecord;

/// Current on-disk record layout. Any other value is rejected.
pub const RECORD_VERSION: u32 = 3;
