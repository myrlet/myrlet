//! `worker/worker.yaml`: the Worker-level Hub connection, Slot count, capabilities, and
//! ordered Executor adapters (`storage.md`).
//!
//! YAML only: environment variables never override it. `hub`, `hubCaFile`,
//! `shutdownTimeoutMs`, and Executor `path` / `args` stay local and are never
//! reported; only the derived inventory (`slots`, `capabilities`, ordered `executors` with
//! their optional ACP instance names and advisory model lists, and the bounded display-only
//! `osFamily`) leaves the Worker.
//!
//! The module is split by responsibility: [`executor`] owns one Executor definition and its
//! local executable preflight, [`error`] owns the stable failure diagnostics, and this module
//! owns the whole Worker configuration and its validation.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use protocol::open_private_read;
#[cfg(test)]
use protocol::InventoryValidationError;
use protocol::{
    effective_executor_name, is_capability_name, is_executor_name, ExecutorInventory, ExecutorKind,
    OsFamily, WorkerInventory, MAX_EXECUTOR_INSTANCES, MAX_EXECUTOR_KINDS, MAX_WORKER_CAPABILITIES,
};
use protocol::{write_private_file_atomic, SlotId, MAX_SLOTS};
use serde::{Deserialize, Serialize};
use url::Url;

mod error;
mod executor;

pub use error::ConfigError;
pub use executor::ExecutorKey;
use executor::{
    check_executable_candidates, has_path_separator, resolve_on_path, validate_executor_program,
};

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
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerConfig {
    /// Hub base URL the Worker connects to.
    pub hub: String,
    /// Optional extra CA bundle added to the Mozilla roots for `wss://`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub_ca_file: Option<PathBuf>,
    /// Drain bound on `SIGTERM` / `SIGINT`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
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
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutorConfig {
    pub kind: ExecutorKind,
    /// Optional lowercase alias for a named `acp` instance. Other kinds and an unnamed
    /// single `acp` omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Local binary; default is the kind's name resolved from `PATH` (`/bin/sh` for
    /// `process`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// Only `process` and `acp` accept `args`; any other kind naming `args` is rejected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    /// Advisory native CLI model strings for this Executor. Missing or empty means the
    /// Harness default; Myrlet never probes, installs, or validates a Task value against it.
    #[serde(default)]
    pub models: Vec<String>,
}

impl ExecutorConfig {
    /// Stable per-Worker identity for this configured Executor instance: its kind plus the
    /// optional ACP alias. A single unnamed `acp` keeps `name: None` for backward-compatible
    /// configuration and wire reporting.
    pub fn key(&self) -> ExecutorKey {
        ExecutorKey {
            kind: self.kind,
            name: self.name.clone(),
        }
    }

    /// Human-readable Executor identity for diagnostics.
    pub fn label(&self) -> String {
        match &self.name {
            Some(name) => format!("{} ({name})", self.kind.as_str()),
            None => self.kind.as_str().to_owned(),
        }
    }

    /// Whether two definitions launch the same adapter. Advisory models do not affect
    /// the adapter process, so an existing adapter can be reused when only models change.
    pub fn same_launch_as(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.name == other.name
            && self.path == other.path
            && self.args == other.args
    }

    /// Default executable when `path` is omitted, matching the adapters' launch defaults.
    pub fn default_program(&self) -> PathBuf {
        match self.kind {
            ExecutorKind::Process => PathBuf::from("/bin/sh"),
            _ => PathBuf::from(self.kind.as_str()),
        }
    }

    /// Preflight that this Executor's configured/default executable exists, is a regular
    /// executable file, and is not a directory. Bare names resolve on `PATH` exactly as a
    /// native launch would; configured paths containing a separator are checked directly.
    pub fn check_executable(&self) -> Result<(), ConfigError> {
        let label = self.label();
        let configured = self.path.clone();
        let program = configured.clone().unwrap_or_else(|| self.default_program());
        validate_executor_program(&label, &program)?;
        let direct = program.is_absolute() || has_path_separator(&program);
        let candidates: Vec<PathBuf> = if direct {
            vec![program.clone()]
        } else {
            resolve_on_path(&program)
        };
        if candidates.is_empty() {
            return Err(ConfigError::ExecutableNotOnPath {
                executor: label,
                program,
            });
        }
        check_executable_candidates(&label, &program, direct, candidates)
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

    /// Serialize this configuration as canonical `worker.yaml` text.
    ///
    /// Optional fields are omitted rather than written as YAML nulls. The output always
    /// ends with a newline.
    pub fn to_yaml(&self) -> Result<String, ConfigError> {
        let mut yaml = serde_saphyr::to_string(self).map_err(|error| ConfigError::Serialize {
            message: error.to_string(),
        })?;
        if !yaml.ends_with('\n') {
            yaml.push('\n');
        }
        Ok(yaml)
    }

    /// Validate, serialize, re-validate the serialized text, and atomically replace `path`
    /// with a private (`0600`) `worker.yaml`.
    ///
    /// The existing file is left untouched when serialization or validation fails, or when
    /// the destination is not a private non-symlink file in a private directory. The
    /// temporary sibling is written and synced before the rename, so a crash can never
    /// expose a partial configuration. `hub`, `hubCaFile`, and `shutdownTimeoutMs` are
    /// preserved exactly as loaded.
    pub fn write_atomic(&self, path: &Path) -> Result<(), ConfigError> {
        self.validate()?;
        let yaml = self.to_yaml()?;
        let reparsed: Self = serde_saphyr::from_str(&yaml).map_err(|error| ConfigError::Parse {
            path: path.to_path_buf(),
            message: error.to_string(),
        })?;
        reparsed.validate()?;
        if reparsed != *self {
            return Err(ConfigError::RoundTrip);
        }
        write_private_file_atomic(path, yaml.as_bytes())?;
        Ok(())
    }

    /// Fail-closed structural checks: usable Hub URL, bounded Slots and capability names,
    /// unique Executor kinds, `args` only for `process`/`acp`, and a valid derived inventory.
    pub fn validate(&self) -> Result<(), ConfigError> {
        // Runtime transport concatenates paths onto `hub` as stored, so a whitespace-padded
        // value that only parses after trimming must not pass validation.
        if self.hub.trim() != self.hub {
            return Err(ConfigError::InvalidHubUrl {
                message: "hub must not have leading or trailing whitespace".to_owned(),
            });
        }
        let url = Url::parse(&self.hub).map_err(|error| ConfigError::InvalidHubUrl {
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
        if self.executors.len() > MAX_EXECUTOR_INSTANCES {
            return Err(ConfigError::TooManyExecutors {
                reported: self.executors.len(),
            });
        }
        let mut kinds = HashSet::with_capacity(self.executors.len());
        let mut acp_names = HashSet::with_capacity(self.executors.len());
        for executor in &self.executors {
            if executor.kind == ExecutorKind::Acp {
                if let Some(name) = &executor.name {
                    if !is_executor_name(name) {
                        return Err(ConfigError::InvalidExecutorName { name: name.clone() });
                    }
                }
                let effective = effective_executor_name(executor.kind, executor.name.as_deref());
                if !acp_names.insert(effective.to_owned()) {
                    return Err(ConfigError::DuplicateExecutorName {
                        name: effective.to_owned(),
                    });
                }
                kinds.insert(executor.kind);
            } else {
                if let Some(name) = &executor.name {
                    return Err(ConfigError::UnexpectedName {
                        kind: executor.kind.as_str(),
                        name: name.clone(),
                    });
                }
                if !kinds.insert(executor.kind) {
                    return Err(ConfigError::DuplicateKind {
                        kind: executor.kind.as_str(),
                    });
                }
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
            if let Some(path) = executor.path.as_deref() {
                validate_executor_program(&executor.label(), path)?;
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
        if kinds.len() > MAX_EXECUTOR_KINDS {
            return Err(ConfigError::TooManyExecutorKinds {
                reported: kinds.len(),
            });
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

    /// The configured Executor definition for `kind`, if any. When several named `acp`
    /// instances are configured this returns the first in declaration order.
    pub fn executor(&self, kind: ExecutorKind) -> Option<&ExecutorConfig> {
        self.executors.iter().find(|executor| executor.kind == kind)
    }

    /// Select the configured Executor instance for `kind` and one Task stage: the soft
    /// `preferredExecutorName` first, then the soft `preferredModel` against that kind's
    /// advisory model lists, then declaration order. The selected model is still passed
    /// unchanged to the launch; this only chooses among same-kind instances.
    pub fn select_executor(
        &self,
        kind: ExecutorKind,
        preferred_name: Option<&str>,
        preferred_model: Option<&str>,
    ) -> Option<&ExecutorConfig> {
        let first = self
            .executors
            .iter()
            .find(|executor| executor.kind == kind)?;
        if let Some(name) = preferred_name {
            if let Some(selected) = self.executors.iter().find(|executor| {
                executor.kind == kind
                    && effective_executor_name(executor.kind, executor.name.as_deref()) == name
            }) {
                return Some(selected);
            }
        }
        if let Some(model) = preferred_model {
            if let Some(selected) = self.executors.iter().find(|executor| {
                executor.kind == kind && executor.models.iter().any(|listed| listed == model)
            }) {
                return Some(selected);
            }
        }
        Some(first)
    }

    /// Resolve every configured Executor's executable under the current environment.
    /// Called by `myrlet check config`; it reads filesystem metadata only and never
    /// launches a process or contacts the Hub.
    pub fn check_executables(&self) -> Result<(), ConfigError> {
        for executor in &self.executors {
            executor.check_executable()?;
        }
        Ok(())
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
                    name: executor.name.clone(),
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

#[cfg(test)]
mod tests;

#[cfg(test)]
mod validation_tests {
    use super::*;

    fn config() -> WorkerConfig {
        WorkerConfig {
            hub: "http://127.0.0.1:4140".into(),
            hub_ca_file: None,
            shutdown_timeout_ms: None,
            slots: 1,
            capabilities: Vec::new(),
            executors: vec![ExecutorConfig {
                kind: ExecutorKind::Claude,
                name: None,
                path: Some("/bin/true".into()),
                args: None,
                models: Vec::new(),
            }],
        }
    }

    #[test]
    fn whitespace_padded_hub_url_is_rejected_instead_of_trimmed() {
        let mut padded = config();
        padded.hub = " http://127.0.0.1:4140 ".into();
        assert!(matches!(
            padded.validate(),
            Err(ConfigError::InvalidHubUrl { .. })
        ));
        assert!(config().validate().is_ok());
    }
}
