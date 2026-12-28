//! Structured `worker.yaml` validation and preflight failures.

use std::path::PathBuf;

use protocol::{
    InventoryValidationError, MAX_EXECUTOR_INSTANCES, MAX_EXECUTOR_KINDS, MAX_SLOTS,
    MAX_WORKER_CAPABILITIES,
};

/// Worker configuration failures.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("Worker configuration at {path:?} is unreadable: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Worker configuration at {path:?} is not valid YAML: {message}")]
    Parse { path: PathBuf, message: String },
    #[error("hub is invalid: {message}")]
    InvalidHubUrl { message: String },
    #[error("worker.yaml reports {reported} slots, maximum is {MAX_SLOTS}")]
    TooManySlots { reported: u16 },
    #[error("worker.yaml configures {reported} executors, maximum is {MAX_EXECUTOR_INSTANCES}")]
    TooManyExecutors { reported: usize },
    #[error("worker.yaml configures {reported} executor kinds, maximum is {MAX_EXECUTOR_KINDS}")]
    TooManyExecutorKinds { reported: usize },
    #[error("worker.yaml configures the executor kind {kind:?} more than once")]
    DuplicateKind { kind: &'static str },
    #[error("worker.yaml names an acp executor {name:?} more than once")]
    DuplicateExecutorName { name: String },
    #[error("worker.yaml executor name {name:?} is not a valid lowercase alias")]
    InvalidExecutorName { name: String },
    #[error("worker.yaml executor kind {kind:?} must not declare a name ({name:?}); only acp instances are named")]
    UnexpectedName { kind: &'static str, name: String },
    #[error("executor {executor} executable {program:?} was not found on PATH")]
    ExecutableNotOnPath { executor: String, program: PathBuf },
    #[error("executor {executor} path {program:?} does not exist")]
    ExecutableNotFound { executor: String, program: PathBuf },
    #[error("executor {executor} path {program:?} is not a regular executable file")]
    ExecutableNotFile { executor: String, program: PathBuf },
    #[error("executor {executor} path {program:?} is not executable")]
    ExecutableNotExecutable { executor: String, program: PathBuf },
    #[error("executor {executor} path {program:?} could not be inspected: {source}")]
    ExecutableUnreadable {
        executor: String,
        program: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("executor kind {kind:?} must not declare args; only process and acp do")]
    UnexpectedArgs { kind: &'static str },
    #[error("executor kind {kind:?} has an empty path")]
    EmptyPath { kind: &'static str },
    #[error("executor {executor} path {path:?} must be absolute or a bare executable name resolved on PATH")]
    RelativeExecutorPath { executor: String, path: PathBuf },
    #[error("executor kind {kind:?} declares an empty model name")]
    EmptyModelName { kind: &'static str },
    #[error("executor kind {kind:?} declares the model {model:?} more than once")]
    DuplicateModelName { kind: &'static str, model: String },
    #[error("worker.yaml has slots but configures no executor")]
    NoExecutor,
    #[error("capability name {name:?} is not a valid capability name")]
    InvalidCapability { name: String },
    #[error("worker.yaml reports {reported} capabilities, maximum is {MAX_WORKER_CAPABILITIES}")]
    TooManyCapabilities { reported: usize },
    #[error("worker.yaml field {field:?} cannot be hot-reloaded; restart the Worker to apply it")]
    NonReloadable { field: &'static str },
    #[error("Worker configuration could not be serialized: {message}")]
    Serialize { message: String },
    #[error("serialized Worker configuration did not round-trip to the same values")]
    RoundTrip,
    #[error(transparent)]
    Inventory(#[from] InventoryValidationError),
    #[error(transparent)]
    Path(#[from] protocol::PathError),
}
