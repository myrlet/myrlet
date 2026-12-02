//! `worker/worker.yaml`: the Worker-level Hub connection, Slot count, capabilities, and
//! ordered Executor adapters (`configuration.md`).
//!
//! YAML only: environment variables never override it. `hub`, `hubCaFile`,
//! `shutdownTimeoutMs`, and Executor `path` / `args` stay local and are never reported;
//! only the derived inventory (`slots`, `capabilities`, `executorKinds`) leaves the Worker.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use myrlet_protocol::inventory::{
    is_capability_name, ExecutorKind, InventoryValidationError, WorkerInventory,
    MAX_EXECUTOR_KINDS, MAX_WORKER_CAPABILITIES,
};
use myrlet_protocol::paths::open_private_read;
use myrlet_protocol::{SlotId, MAX_SLOTS, MAX_WORKER_PROMPT_BYTES};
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
    /// Optional Worker-level prompt captured by every Task claim and read on demand through
    /// the local `context show` command. It is never reported in `worker.hello` inventory.
    pub prompt: Option<String>,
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

/// One configured Harness adapter: `kind`, an optional local `path`, and `args` only for
/// the plain `process` Executor. There is no Executor `id` and no Executor timeout.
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
        if let Some(prompt) = &self.prompt {
            if prompt.trim().is_empty() {
                return Err(ConfigError::EmptyPrompt);
            }
            if prompt.contains('\0') {
                return Err(ConfigError::PromptContainsNul);
            }
            if prompt.len() > MAX_WORKER_PROMPT_BYTES {
                return Err(ConfigError::PromptTooLong);
            }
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
            executor_kinds: self
                .executors
                .iter()
                .map(|executor| executor.kind)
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
    #[error("prompt must not be empty; remove the key to disable the Worker prompt")]
    EmptyPrompt,
    #[error("prompt must not contain NUL")]
    PromptContainsNul,
    #[error("prompt exceeds the maximum size")]
    PromptTooLong,
    #[error("worker.yaml configures {reported} executors, maximum is {MAX_EXECUTOR_KINDS}")]
    TooManyExecutors { reported: usize },
    #[error("worker.yaml configures the executor kind {kind:?} more than once")]
    DuplicateKind { kind: &'static str },
    #[error("executor kind {kind:?} must not declare args; only process does")]
    UnexpectedArgs { kind: &'static str },
    #[error("executor kind {kind:?} has an empty path")]
    EmptyPath { kind: &'static str },
    #[error("worker.yaml has slots but configures no executor")]
    NoExecutor,
    #[error("capability name {name:?} is not a valid capability name")]
    InvalidCapability { name: String },
    #[error("worker.yaml reports {reported} capabilities, maximum is {MAX_WORKER_CAPABILITIES}")]
    TooManyCapabilities { reported: usize },
    #[error(transparent)]
    Inventory(#[from] InventoryValidationError),
    #[error(transparent)]
    Path(#[from] myrlet_protocol::paths::PathError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use myrlet_protocol::MAX_WORKER_PROMPT_BYTES;

    fn config(prompt: Option<&str>) -> WorkerConfig {
        WorkerConfig {
            hub: "http://127.0.0.1:4140".into(),
            hub_ca_file: None,
            shutdown_timeout_ms: None,
            prompt: prompt.map(str::to_owned),
            slots: 1,
            capabilities: Vec::new(),
            executors: vec![ExecutorConfig {
                kind: ExecutorKind::Claude,
                path: Some("/bin/true".into()),
                args: None,
            }],
        }
    }

    #[test]
    fn worker_prompt_is_validated_but_never_reported_as_inventory() {
        assert!(config(Some("Worker context.")).validate().is_ok());
        assert!(matches!(
            config(Some("   ")).validate(),
            Err(ConfigError::EmptyPrompt)
        ));
        assert!(matches!(
            config(Some("before\0after")).validate(),
            Err(ConfigError::PromptContainsNul)
        ));
        assert!(matches!(
            config(Some(&"p".repeat(MAX_WORKER_PROMPT_BYTES + 1))).validate(),
            Err(ConfigError::PromptTooLong)
        ));
        let inventory = config(Some("Worker context.")).inventory();
        let wire = serde_json::to_value(inventory).unwrap();
        assert!(wire.get("prompt").is_none());
        assert_eq!(
            wire,
            serde_json::json!({
                "slots": 1,
                "capabilities": [],
                "executorKinds": ["claude"],
            })
        );
    }
}
