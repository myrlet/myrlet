//! `worker/worker.yaml`: the Worker-level Hub connection, Slot count, capabilities, and
//! ordered Executor adapters (`storage.md`).
//!
//! YAML only: environment variables never override it. `hub`, `hubCaFile`,
//! `shutdownTimeoutMs`, and Executor `path` / `args` stay local and are never
//! reported; only the derived inventory (`slots`, `capabilities`, ordered `executors` with
//! their advisory model lists, and the bounded display-only `osFamily`) leaves the Worker.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use protocol::open_private_read;
use protocol::{
    is_capability_name, ExecutorInventory, ExecutorKind, InventoryValidationError, OsFamily,
    WorkerInventory, MAX_EXECUTOR_KINDS, MAX_WORKER_CAPABILITIES,
};
use protocol::{SlotId, MAX_SLOTS};
use serde::Deserialize;
use url::Url;

const DEFAULT_SHUTDOWN_TIMEOUT_MS: u64 = 30_000;

/// The OS family of the environment running this Worker process.
///
/// Derived from the Rust target OS, never host probing; an unknown target returns `None`
/// so detection failure leaves registration and scheduling behavior intact.
pub fn detect_os_family() -> Option<OsFamily> {
    match std::env::consts::OS {
        "linux" => Some(OsFamily::Linux),
        "macos" => Some(OsFamily::Macos),
        "windows" => Some(OsFamily::Windows),
        "android" => Some(OsFamily::Android),
        "ios" => Some(OsFamily::Ios),
        _ => None,
    }
}

/// Flat Worker configuration; unknown keys are rejected.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerConfig {
    /// Hub base URL the Worker connects to.
    pub hub: String,
    /// Optional extra CA bundle added to the Mozilla roots for `wss://`.
    pub hub_ca_file: Option<PathBuf>,
    /// Drain bound on `SIGTERM` / `SIGINT`.
    pub shutdown_timeout_ms: Option<u64>,
    /// Slot count; the derived Slot IDs are `slot-1` … `slot-N`.
    #[serde(default)]
    pub slots: u16,
    /// Worker-level capability names from the Hub's Capability list.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Ordered Executors; the first configured kind is the default.
    #[serde(default)]
    pub executors: Vec<ExecutorConfig>,
}

/// One configured Harness adapter: `kind`, an optional local `path`, `args` for the plain
/// `process` Executor and the generic `acp` Executor, an optional operator-maintained
/// `models` list. There is no Executor `id` and no Executor timeout.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutorConfig {
    pub kind: ExecutorKind,
    /// Local binary; default is the kind's name resolved from `PATH` (`/bin/sh` for
    /// `process`).
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// Only `process` and `acp` accept `args`; any other kind naming `args` is rejected.
    #[serde(default)]
    pub args: Option<Vec<String>>,
    /// Advisory native CLI model strings for this Executor. Missing or empty means the
    /// Harness default; Myrlet never probes, installs, or validates a Task value against it.
    #[serde(default)]
    pub models: Vec<String>,
}

impl ExecutorConfig {
    /// Whether two definitions launch the same adapter. Advisory models do not affect
    /// the adapter process, so an existing adapter can be reused when only models change.
    pub fn same_launch_as(&self, other: &Self) -> bool {
        self.kind == other.kind && self.path == other.path && self.args == other.args
    }
}

impl WorkerConfig {
    /// Parse `worker.yaml` from `path` and validate it. No environment variable overrides
    /// any value; only `MYRLET_HOME` locates the file.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let file = open_private_read(path)?;
        let text = std::io::read_to_string(file).map_err(|source| ConfigError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let config: Self = serde_saphyr::from_str(&text).map_err(|error| ConfigError::Parse {
            path: path.to_path_buf(),
            message: error.to_string(),
        })?;
        config.validate()?;
        Ok(config)
    }

    /// Fail-closed structural checks: usable Hub URL, bounded Slots and capability names,
    /// unique Executor kinds, `args` only for `process`/`acp`, and a valid derived inventory.
    pub fn validate(&self) -> Result<(), ConfigError> {
        let url = Url::parse(self.hub.trim()).map_err(|error| ConfigError::InvalidHubUrl {
            message: error.to_string(),
        })?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(ConfigError::InvalidHubUrl {
                message:
                    "hub must be an http(s) URL with a host and no userinfo, query or fragment"
                        .to_owned(),
            });
        }
        if self.slots > MAX_SLOTS {
            return Err(ConfigError::TooManySlots {
                reported: self.slots,
            });
        }
        if self.executors.len() > MAX_EXECUTOR_KINDS {
            return Err(ConfigError::TooManyExecutors {
                reported: self.executors.len(),
            });
        }
        let mut kinds = HashSet::with_capacity(self.executors.len());
        for executor in &self.executors {
            if !kinds.insert(executor.kind) {
                return Err(ConfigError::DuplicateKind {
                    kind: executor.kind.as_str(),
                });
            }
            if executor.args.is_some()
                && !matches!(executor.kind, ExecutorKind::Process | ExecutorKind::Acp)
            {
                return Err(ConfigError::UnexpectedArgs {
                    kind: executor.kind.as_str(),
                });
            }
            if executor
                .path
                .as_ref()
                .is_some_and(|path| path.as_os_str().is_empty())
            {
                return Err(ConfigError::EmptyPath {
                    kind: executor.kind.as_str(),
                });
            }
            let mut models = HashSet::with_capacity(executor.models.len());
            for model in &executor.models {
                if model.trim().is_empty() {
                    return Err(ConfigError::EmptyModelName {
                        kind: executor.kind.as_str(),
                    });
                }
                if !models.insert(model) {
                    return Err(ConfigError::DuplicateModelName {
                        kind: executor.kind.as_str(),
                        model: model.clone(),
                    });
                }
            }
        }
        if self.slots > 0 && self.executors.is_empty() {
            return Err(ConfigError::NoExecutor);
        }
        if let Some(invalid) = self
            .capabilities
            .iter()
            .find(|name| !is_capability_name(name))
        {
            return Err(ConfigError::InvalidCapability {
                name: invalid.clone(),
            });
        }
        if self.capabilities.len() > MAX_WORKER_CAPABILITIES {
            return Err(ConfigError::TooManyCapabilities {
                reported: self.capabilities.len(),
            });
        }
        self.inventory().validate()?;
        Ok(())
    }

    /// Check that `next` changes only fields a running Worker may hot-reload.
    ///
    /// Connection and process-lifetime settings (`hub`, `hubCaFile`,
    /// `shutdownTimeoutMs`) require a restart; the reload is rejected atomically rather
    /// than partially applying inventory changes.
    pub fn validate_reload_from(&self, next: &Self) -> Result<(), ConfigError> {
        for (field, changed) in [
            ("hub", self.hub != next.hub),
            ("hubCaFile", self.hub_ca_file != next.hub_ca_file),
            (
                "shutdownTimeoutMs",
                self.shutdown_timeout_ms() != next.shutdown_timeout_ms(),
            ),
        ] {
            if changed {
                return Err(ConfigError::NonReloadable { field });
            }
        }
        Ok(())
    }

    /// The configured Executor definition for `kind`, if any.
    pub fn executor(&self, kind: ExecutorKind) -> Option<&ExecutorConfig> {
        self.executors.iter().find(|executor| executor.kind == kind)
    }

    /// Reportable inventory for `worker.hello` and inventory-refresh heartbeats.
    pub fn inventory(&self) -> WorkerInventory {
        WorkerInventory {
            slots: self.slots,
            capabilities: self.capabilities.clone(),
            executors: self
                .executors
                .iter()
                .map(|executor| ExecutorInventory {
                    kind: executor.kind,
                    models: executor.models.clone(),
                })
                .collect(),
            os_family: detect_os_family(),
        }
    }

    /// The derived Slot IDs `slot-1` … `slot-N`.
    pub fn slot_ids(&self) -> Vec<SlotId> {
        (1..=self.slots)
            .map(|index| SlotId::new(format!("slot-{index}")))
            .collect()
    }

    /// Graceful shutdown drain bound in milliseconds (default 30 s).
    pub fn shutdown_timeout_ms(&self) -> u64 {
        self.shutdown_timeout_ms
            .unwrap_or(DEFAULT_SHUTDOWN_TIMEOUT_MS)
    }
}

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
    #[error("worker.yaml configures {reported} executors, maximum is {MAX_EXECUTOR_KINDS}")]
    TooManyExecutors { reported: usize },
    #[error("worker.yaml configures the executor kind {kind:?} more than once")]
    DuplicateKind { kind: &'static str },
    #[error("executor kind {kind:?} must not declare args; only process and acp do")]
    UnexpectedArgs { kind: &'static str },
    #[error("executor kind {kind:?} has an empty path")]
    EmptyPath { kind: &'static str },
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
    #[error(transparent)]
    Inventory(#[from] InventoryValidationError),
    #[error(transparent)]
    Path(#[from] protocol::PathError),
}

#[cfg(test)]
mod tests;
