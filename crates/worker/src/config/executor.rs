//! One configured Harness adapter: its identity, launch defaults, and the local executable
//! preflight used by `myrlet check config` and reload/update validation.

use std::path::{Path, PathBuf};

use super::ConfigError;
use protocol::ExecutorKind;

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
pub(super) fn has_path_separator(path: &Path) -> bool {
    path.as_os_str()
        .to_string_lossy()
        .chars()
        .any(std::path::is_separator)
}

pub(super) fn resolve_on_path(program: &Path) -> Vec<PathBuf> {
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
pub(super) fn check_executable_candidates(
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
pub(super) fn is_executable(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
pub(super) fn is_executable(_metadata: &std::fs::Metadata) -> bool {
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
