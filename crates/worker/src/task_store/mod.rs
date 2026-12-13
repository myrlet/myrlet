//! Worker per-Task local store: one `worker/tasks/<taskId>/task.json` record per Task,
//! loaded into an in-memory index at startup with write-through (`storage.md`,
//! `worker-protocol.md#worker-local-state-control-socket-and-shutdown`).
//!
//! `task.json` is Worker-private: it holds Task correlation, pending Finish/cancel/Result
//! intent, the last content hashes, the Activity `events.jsonl` read offset, and the last
//! uploaded Activity `seq`. The Harness owns `progress.json` and `result.md`; the Worker
//! never writes them. There is no separate state, progress, results, or inventory directory.
//!
//! The module is split by responsibility: [`record`] owns the durable record and its state
//! transitions, [`filesystem`] owns loading and canonical path validation, and [`store`]
//! owns the in-memory index and its write-through operations.

mod filesystem;
mod paths;
mod record;
mod store;

#[cfg(test)]
mod tests;

pub(crate) use paths::TaskPaths;
pub use record::{
    CancelReport, LifecycleQueue, LocalRound, LocalTaskRecord, PendingArtifact,
    PendingLink, PendingProgress, PendingResult, RoundProgress, RECORD_VERSION,
};
pub use store::{StoreError, TaskStore};
