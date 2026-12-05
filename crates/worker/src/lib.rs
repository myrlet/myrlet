//! Worker local Task store, Progress/Result file watches, Activity capture, and thin
//! Harness adapters.

mod activity;
mod adapter;
mod archive;
mod deliverable;
mod private_file;
mod process_group;
mod progress_watch;
mod result_watch;
mod task_store;

pub use activity::tail::{ActivityBatch, ActivityCheckpoint, ActivityTailer, PendingCorrelation};
pub use activity::{ActivityEvent, ActivityParser, ActivityStatus, Projected, RunFacts, Usage};
pub use adapter::harness::{HarnessCliAdapter, HarnessKind};
pub use adapter::process::ProcessAdapter;
pub use adapter::runner::ProcessRunner;
pub use adapter::{
    build_startup_prompt, AdapterError, ExecutorAdapter, HandlingEnded, SpawnSpec,
    StartupPromptError, SubmitRequest, EXIT_CHANNEL_CAPACITY, MAX_STARTUP_PROMPT_BYTES,
};
pub use archive::{chunk_at, compress_events, CompressedArchive};
pub use deliverable::{stage_artifact, StagedArtifact, StagingError};
pub use process_group::*;
pub use progress_watch::{read_local_progress, LocalProgress, ProgressReadError, ProgressSnapshot};
pub use result_watch::{read_result, LocalResult, LocalResultError};
pub use task_store::{
    CancelReport, FinishState, LocalTaskRecord, PendingArtifact, PendingLink, PendingProgress,
    PendingResult, StoreError, TaskStore,
};
