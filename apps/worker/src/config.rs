//! `worker/worker.yaml`: the Worker-level Hub connection, Slot count, capabilities, and
//! ordered Executor adapters (`storage.md`).
//!
//! YAML only: environment variables never override it. `hub`, `hubCaFile`,
//! `shutdownTimeoutMs`, and Executor `path` / `args` stay local and are never reported;
//! only the derived inventory (`slots`, `capabilities`, ordered `executors` with their
//! advisory model lists) leaves the Worker.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use myrlet_protocol::open_private_read;
use myrlet_protocol::{
    is_capability_name, ExecutorInventory, ExecutorKind, InventoryValidationError, WorkerInventory,
    MAX_EXECUTOR_KINDS, MAX_WORKER_CAPABILITIES,
};
use myrlet_protocol::{SlotId, MAX_SLOTS};
use myrlet_worker::{ExecutorAdapter, HarnessCliAdapter, HarnessKind, ProcessAdapter};
use serde::Deserialize;
use url::Url;

const DEFAULT_SHUTDOWN_TIMEOUT_MS: u64 = 30_000;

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

/// One configured Harness adapter: `kind`, an optional local `path`, `args` only for
/// the plain `process` Executor, and an optional operator-maintained `models` list.
/// There is no Executor `id` and no Executor timeout.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutorConfig {
    pub kind: ExecutorKind,
    /// Local binary; default is the kind's name resolved from `PATH` (`/bin/sh` for
    /// `process`).
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// Only `process` accepts `args`; any other kind naming `args` is rejected.
    #[serde(default)]
    pub args: Option<Vec<String>>,
    /// Advisory native CLI model strings for this Executor. Missing or empty means the
    /// Harness default; Myrlet never probes, installs, or validates a Task value against it.
    #[serde(default)]
    pub models: Vec<String>,
    /// Optional local read locator for this Harness's native Session store: an absolute
    /// path or one beginning with `~/`, expanded against the actual execution user's home.
    /// Never resolved against a Task CWD and never passed to the Harness as a storage
    /// override. The Process Executor does not accept it.
    #[serde(default)]
    pub session_dir: Option<PathBuf>,
}

/// Reject a `sessionDir` that is not an absolute path or a `~/` home-relative path, and
/// never accept one on the `process` Executor, which has no native Session store.
fn validate_session_dir(kind: ExecutorKind, session_dir: &Path) -> Result<(), ConfigError> {
    if kind == ExecutorKind::Process {
        return Err(ConfigError::UnexpectedSessionDir {
            kind: kind.as_str(),
        });
    }
    let text = session_dir.as_os_str().to_string_lossy();
    if text.is_empty() {
        return Err(ConfigError::InvalidSessionDir {
            kind: kind.as_str(),
            message: "sessionDir must not be empty".to_owned(),
        });
    }
    if text.starts_with("~/") || text == "~" {
        return Ok(());
    }
    if session_dir.is_absolute() {
        return Ok(());
    }
    Err(ConfigError::InvalidSessionDir {
        kind: kind.as_str(),
        message: "sessionDir must be an absolute path or begin with '~/'".to_owned(),
    })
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
    /// unique Executor kinds, `args` only for `process`, and a valid derived inventory.
    pub fn validate(&self) -> Result<(), ConfigError> {
        let url = Url::parse(self.hub.trim()).map_err(|error| ConfigError::InvalidHubUrl {
            message: error.to_string(),
        })?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
            return Err(ConfigError::InvalidHubUrl {
                message: "hub must be an http(s) URL with a host".to_owned(),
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
            if executor.args.is_some() && executor.kind != ExecutorKind::Process {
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
            if let Some(session_dir) = &executor.session_dir {
                validate_session_dir(executor.kind, session_dir)?;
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

    /// Reportable inventory for `worker.hello`.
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
        }
    }

    /// The derived Slot IDs `slot-1` … `slot-N`.
    pub fn slot_ids(&self) -> Vec<SlotId> {
        (1..=self.slots)
            .map(|index| SlotId::new(format!("slot-{index}")))
            .collect()
    }

    /// Enabled adapters keyed by Executor kind.
    pub fn build_adapters(&self) -> Vec<(ExecutorKind, Arc<dyn ExecutorAdapter>)> {
        self.executors
            .iter()
            .map(|executor| (executor.kind, executor.build()))
            .collect()
    }

    /// The Executor selected when a claim omits a kind: the Task's preference when this
    /// Worker configures it, else the first configured Executor.
    pub fn resolve_kind(&self, preferred: Option<ExecutorKind>) -> Option<ExecutorKind> {
        preferred
            .filter(|kind| self.executors.iter().any(|executor| executor.kind == *kind))
            .or_else(|| self.executors.first().map(|executor| executor.kind))
    }

    /// Graceful shutdown drain bound in milliseconds (default 30 s).
    pub fn shutdown_timeout_ms(&self) -> u64 {
        self.shutdown_timeout_ms
            .unwrap_or(DEFAULT_SHUTDOWN_TIMEOUT_MS)
    }

    /// This Executor's resolved native Session root, expanded against the actual execution
    /// user's home. `None` for the Process Executor or when the kind is not configured.
    pub fn session_root(
        &self,
        kind: ExecutorKind,
        home: Option<&Path>,
    ) -> Option<myrlet_worker::SessionRoot> {
        let executor = self
            .executors
            .iter()
            .find(|executor| executor.kind == kind)?;
        if executor.kind == ExecutorKind::Process {
            return None;
        }
        let path = match &executor.session_dir {
            Some(path) => expand_session_dir(path, home)?,
            None => native_default_session_dir(kind, home)?,
        };
        Some(myrlet_worker::SessionRoot { path })
    }
}

/// Expand a configured `sessionDir`: absolute paths are used as-is and a `~/…` path is
/// expanded against the actual execution user's home. Any other relative path (and a `~/`
/// path when the home is unknown) has no meaning for this Worker.
fn expand_session_dir(configured: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let text = configured.as_os_str().to_string_lossy();
    if let Some(rest) = text.strip_prefix("~/") {
        return Some(home?.join(rest));
    }
    if text == "~" {
        return Some(home?.to_path_buf());
    }
    configured.is_absolute().then(|| configured.to_path_buf())
}

/// The native default Session root for a Harness kind, honoring the documented environment
/// overrides (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `PI_CODING_AGENT_SESSION_DIR`) before `~`.
fn native_default_session_dir(kind: ExecutorKind, home: Option<&Path>) -> Option<PathBuf> {
    let env = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
    };
    let home = home?;
    match kind {
        ExecutorKind::Claude => Some(
            env("CLAUDE_CONFIG_DIR")
                .unwrap_or_else(|| home.join(".claude"))
                .join("projects"),
        ),
        ExecutorKind::Codex => Some(
            env("CODEX_HOME")
                .unwrap_or_else(|| home.join(".codex"))
                .join("sessions"),
        ),
        ExecutorKind::Pi => Some(
            env("PI_CODING_AGENT_SESSION_DIR").unwrap_or_else(|| home.join(".pi/agent/sessions")),
        ),
        ExecutorKind::Process => None,
    }
}

impl ExecutorConfig {
    /// Instantiate the adapter for this Executor.
    pub fn build(&self) -> Arc<dyn ExecutorAdapter> {
        let harness = match self.kind {
            ExecutorKind::Claude => Some(HarnessKind::Claude),
            ExecutorKind::Codex => Some(HarnessKind::Codex),
            ExecutorKind::Pi => Some(HarnessKind::Pi),
            ExecutorKind::Process => None,
        };
        match harness {
            Some(kind) => Arc::new(HarnessCliAdapter::new(kind, self.path.clone())),
            None => Arc::new(ProcessAdapter::new(
                self.path.clone(),
                self.args.clone().unwrap_or_default(),
            )),
        }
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
    #[error("executor kind {kind:?} must not declare args; only process does")]
    UnexpectedArgs { kind: &'static str },
    #[error("executor kind {kind:?} has an empty path")]
    EmptyPath { kind: &'static str },
    #[error("executor kind {kind:?} declares an empty model name")]
    EmptyModelName { kind: &'static str },
    #[error("executor kind {kind:?} declares the model {model:?} more than once")]
    DuplicateModelName { kind: &'static str, model: String },
    #[error(
        "executor kind {kind:?} must not declare sessionDir; only Harness Executors have Sessions"
    )]
    UnexpectedSessionDir { kind: &'static str },
    #[error("executor kind {kind:?} has an invalid sessionDir: {message}")]
    InvalidSessionDir { kind: &'static str, message: String },
    #[error("worker.yaml has slots but configures no executor")]
    NoExecutor,
    #[error("capability name {name:?} is not a valid capability name")]
    InvalidCapability { name: String },
    #[error("worker.yaml reports {reported} capabilities, maximum is {MAX_WORKER_CAPABILITIES}")]
    TooManyCapabilities { reported: usize },
    #[error(transparent)]
    Inventory(#[from] InventoryValidationError),
    #[error(transparent)]
    Path(#[from] myrlet_protocol::PathError),
}

#[cfg(test)]
mod tests;
