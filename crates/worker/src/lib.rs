//! Worker local Task store, Progress/Result file watches, Activity capture, and thin
//! Harness adapters.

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
pub mod native_session;
pub mod tls;

pub use activity::tail::{ActivityBatch, ActivityCheckpoint, ActivityTailer, PendingCorrelation};
pub use activity::{
    ActivityEvent, ActivityParser, ActivityStatus, Projected, RunEndOutcome, RunFacts, Usage,
};
pub use adapter::harness::HarnessCliAdapter;
pub use adapter::process::ProcessAdapter;
pub use adapter::runner::{ExecutionPhase, ProcessRunner, Spawned};
pub use adapter::{
    build_startup_prompt, AdapterError, ExecutorAdapter, HandlingEnded, SpawnSpec, StdinMode,
    SubmitRequest, EXIT_CHANNEL_CAPACITY,
};
pub use archive::{chunk_at, compress_events, CompressedArchive};
pub use config::{ConfigError, ExecutorConfig, WorkerConfig};
pub use credentials::{CredentialsError, WorkerCredentials};
pub use deliverable::{stage_artifact, StagedArtifact, StagingError};
pub use harness::{launch_args, HarnessKind};
pub use process_group::*;
pub use progress_watch::{read_local_progress, LocalProgress, ProgressReadError, ProgressSnapshot};
pub use result_watch::{read_result, LocalResult, LocalResultError};
pub use task_store::{
    CancelReport, FinishState, LocalTaskRecord, PendingArtifact, PendingLink, PendingProgress,
    PendingResult, StoreError, TaskStore,
};
pub use tls::{
    build_http_client, build_tls_config, hub_ws_url, plaintext_hub_warning, warn_plaintext_hub,
    TlsError,
};
