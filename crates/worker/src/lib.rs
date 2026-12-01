//! Worker local Task store, Progress/Result file watches, Activity capture, and thin
//! Harness adapters.

pub mod activity;
pub mod adapter;
pub mod process_group;
pub mod progress_watch;
pub mod result_watch;
pub mod task_store;

pub use activity::tail::{ActivityBatch, ActivityCheckpoint, ActivityTailer, PendingToolCall};
pub use adapter::harness::{HarnessCliAdapter, HarnessKind};
pub use adapter::process::ProcessAdapter;
pub use adapter::runner::ProcessRunner;
pub use adapter::{
    build_startup_prompt, AdapterError, ExecutorAdapter, HandlingEnded, SpawnSpec, SubmitRequest,
    EXIT_CHANNEL_CAPACITY,
};
pub use myrlet_protocol::WORKER_PROTOCOL_VERSION;
pub use progress_watch::{
    hex_digest, read_local_progress, LocalProgress, ProgressReadError, ProgressSnapshot,
};
pub use result_watch::{read_result, LocalResult, LocalResultError};
pub use task_store::{LocalTaskRecord, PendingProgress, PendingResult, StoreError, TaskStore};
