//! One configured Harness adapter: its identity, launch defaults, and the local executable
//! preflight used by `myrlet check config` and reload/update validation.

use std::path::{Path, PathBuf};

use protocol::ExecutorKind;
use serde::{Deserialize, Serialize};

use super::ConfigError;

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

/// Identity of one configured Executor instance within a Worker.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExecutorKey {
    pub kind: ExecutorKind,
    pub name: Option<String>,
}

pub(super) fn validate_executor_program(executor: &str, program: &Path) -> Result<(), ConfigError> {
    if program.is_relative() && has_path_separator(program) {
        return Err(ConfigError::RelativeExecutorPath {
            executor: executor.to_owned(),
            path: program.to_path_buf(),
        });
    }
    Ok(())
}

/// Whether `path` names a path rather than a bare executable name. A trailing separator or
/// `.` component (`foo/`, `foo/.`) still makes a relative path path-like even when component
/// normalization reduces it to one component.
fn has_path_separator(path: &Path) -> bool {
    path.as_os_str()
        .to_string_lossy()
        .chars()
        .any(std::path::is_separator)
}

fn resolve_on_path(program: &Path) -> Vec<PathBuf> {
    let Some(path) = std::env::var_os("PATH") else {
        return Vec::new();
    };
    std::env::split_paths(&path)
        .map(|dir| {
            if dir.as_os_str().is_empty() {
                program.to_path_buf()
            } else {
                dir.join(program)
            }
        })
        .collect()
}

/// Resolve the executable across `candidates`. A direct configured path must itself be a
/// regular executable file; a bare name skips non-file entries (for example a directory of
/// the same name earlier on `PATH`) just as a native `PATH` search would.
fn check_executable_candidates(
    label: &str,
    program: &Path,
    direct: bool,
    candidates: Vec<PathBuf>,
) -> Result<(), ConfigError> {
    let mut first_existing: Option<PathBuf> = None;
    let mut first_non_file: Option<PathBuf> = None;
    for candidate in candidates {
        let metadata = match std::fs::metadata(&candidate) {
            Ok(metadata) => metadata,
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => continue,
            Err(source) => {
                return Err(ConfigError::ExecutableUnreadable {
                    executor: label.to_owned(),
                    program: candidate,
                    source,
                });
            }
        };
        if !metadata.is_file() {
            if direct {
                return Err(ConfigError::ExecutableNotFile {
                    executor: label.to_owned(),
                    program: candidate,
                });
            }
            if first_non_file.is_none() {
                first_non_file = Some(candidate);
            }
            continue;
        }
        if is_executable(&metadata) {
            return Ok(());
        }
        if first_existing.is_none() {
            first_existing = Some(candidate);
        }
    }
    match first_existing {
        Some(program) => Err(ConfigError::ExecutableNotExecutable {
            executor: label.to_owned(),
            program,
        }),
        None if first_non_file.is_some() => Err(ConfigError::ExecutableNotFile {
            executor: label.to_owned(),
            program: first_non_file.expect("checked above"),
        }),
        None if direct => Err(ConfigError::ExecutableNotFound {
            executor: label.to_owned(),
            program: program.to_path_buf(),
        }),
        None => Err(ConfigError::ExecutableNotOnPath {
            executor: label.to_owned(),
            program: program.to_path_buf(),
        }),
    }
}

#[cfg(unix)]
fn is_executable(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_metadata: &std::fs::Metadata) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_relative_paths_with_separators_are_still_paths() {
        for path in ["foo/", "foo/.", "./foo", "subdir/agent"] {
            assert!(
                has_path_separator(Path::new(path)),
                "{path:?} contains a separator"
            );
            assert!(
                validate_executor_program("agent", Path::new(path)).is_err(),
                "{path:?} must not be treated as a bare name"
            );
        }
        for bare in ["agent", "claude"] {
            assert!(!has_path_separator(Path::new(bare)));
            assert!(validate_executor_program("agent", Path::new(bare)).is_ok());
        }
        assert!(validate_executor_program("agent", Path::new("/usr/bin/agent")).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn bare_name_path_search_skips_directories_and_keeps_searching() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        // A directory earlier on PATH must be skipped like a native PATH search.
        std::fs::create_dir(first.join("agent")).unwrap();
        let executable = second.join("agent");
        std::fs::write(&executable, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();

        let candidates = vec![first.join("agent"), second.join("agent")];
        assert!(
            check_executable_candidates("agent", Path::new("agent"), false, candidates).is_ok()
        );

        let only_directory = vec![first.join("agent")];
        assert!(matches!(
            check_executable_candidates("agent", Path::new("agent"), false, only_directory),
            Err(ConfigError::ExecutableNotFile { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn direct_and_bare_missing_executables_report_distinct_diagnostics() {
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing");
        assert!(matches!(
            check_executable_candidates("agent", &missing, true, vec![missing.clone()]),
            Err(ConfigError::ExecutableNotFound { .. })
        ));
        assert!(matches!(
            check_executable_candidates("agent", Path::new("agent"), false, Vec::new()),
            Err(ConfigError::ExecutableNotOnPath { .. })
        ));
    }
}
