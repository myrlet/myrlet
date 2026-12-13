//! Worker local Task store, Progress/Result file watches, Activity capture, and thin
//! Harness adapters.
//!
//! The Worker daemon (`apps/worker`) owns the Hub session and decides when each local
//! transition happens; this crate owns the execution side it drives. The `config`,
//! `credentials`, and `tls` modules are also the Worker setup surface the CLI uses.
//! Re-exports below are limited to what those consumers and this crate's own integration
//! tests name.

mod activity;
mod adapter;
mod archive;
mod deliverable;
pub(crate) mod harness;
mod private_file;
mod process_group;
mod progress_watch;
mod result_watch;
mod task_store;

pub mod config;
pub mod credentials;
pub mod tls;

pub use activity::tail::{ActivityCheckpoint, ActivityTailer, PendingCorrelation};
pub use activity::{ActivityEvent, ActivityParser, Projected, RunFacts};
pub use adapter::harness::HarnessCliAdapter;
pub use adapter::process::ProcessAdapter;
pub use adapter::runner::ProcessRunner;
pub use adapter::{
    build_adapters, build_startup_prompt, AdapterError, ExecutorAdapter, HandlingEnded, SpawnSpec,
    StdinMode, SubmitRequest, EXIT_CHANNEL_CAPACITY,
};
pub use archive::{compress_events, CompressedArchive};
pub use config::WorkerConfig;
pub use deliverable::stage_artifact;
pub use harness::{launch_args, HarnessKind};
pub use process_group::{group_alive, probe_identity, Probe, ProcessIdentity, CANCEL_ACK_BOUND};
pub use progress_watch::{read_local_progress, LocalProgress, ProgressSnapshot};
pub use result_watch::{read_result, LocalResult, LocalResultError};
pub use task_store::{
    CancelReport, LocalTaskRecord, PendingArtifact, PendingLink, PendingProgress, PendingResult,
    StoreError, TaskStore,
};
pub use tls::plaintext_hub_warning;
