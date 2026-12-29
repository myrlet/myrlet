//! Worker local Task store, Progress/Result file watches, Activity capture, and thin
//! Harness adapters.
//!
//! The Worker daemon (`apps/worker`) owns the Hub session and decides when each local
//! transition happens; this crate owns the execution side it drives. Worker↔Hub transport,
//! credential pairing, and TLS live in the separate `worker-sdk` crate. The `config` module
//! is the Worker configuration surface the CLI uses. Re-exports below are limited to what
//! those consumers and this crate's own integration tests name.

mod activity;
mod adapter;
mod archive;
mod deliverable;
pub(crate) mod harness;
mod private_file;
mod process_group;
mod progress_watch;
mod result_watch;
pub mod shim;
mod task_store;

pub mod config;

pub use activity::tail::{
    load_activity_checkpoint, process_output, save_activity_checkpoint, ActivityCheckpoint,
    ActivityRoundCollector, ActivityTailer, PendingCorrelation, RoundBoundaryStore,
    RoundToolMetricEntry, TerminalCorrelation,
};
pub use activity::{ActivityEvent, ActivityParser, RoundToolMetrics, RunFacts};
pub use adapter::harness::HarnessCliAdapter;
pub use adapter::process::ProcessAdapter;
pub use adapter::runner::ProcessRunner;
pub use adapter::{
    build_adapters, build_startup_prompt, AdapterError, ExecutorAdapter, HandlingEnded,
    LifecycleSender, RecoverRequest, RecoveryOutcome, ShimInfo, SpawnCallback, SpawnInfo,
    SpawnSpec, StdinMode, SubmitRequest, EXIT_CHANNEL_CAPACITY,
};
pub use archive::{archive_source_metadata, compress_events, CompressedArchive};
pub use config::{ExecutorConfig, ExecutorKey, WorkerConfig};
pub use deliverable::stage_artifact;
pub use harness::{
    launch_args, launch_args_with, HarnessKind, RecoveryCheckpoint, RoundFacts, RoundSignal,
};
pub use process_group::{group_alive, probe_identity, Probe, ProcessIdentity, CANCEL_ACK_BOUND};
pub use progress_watch::{read_local_progress, LocalProgress, ProgressSnapshot};
pub use result_watch::{
    check_markdown, local_result_text, read_result, LocalResult, LocalResultError,
};
pub use task_store::{
    CancelReport, LifecycleQueue, LocalRound, LocalTaskRecord, PendingArtifact, PendingLink,
    PendingProgress, PendingResult, RoundProgress, StoreError, TaskStore, RECORD_VERSION,
};
