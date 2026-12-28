//! `worker.yaml` presence, schema, and Executor executability diagnostics.

use std::fs;

use execution::WorkerConfig;
use protocol::MyrletHome;

use crate::output::doctor::{CheckStatus, DoctorCheck, ExecutorCheck, WorkerConfigCheck};

pub(crate) fn inspect_worker_config(home: &MyrletHome) -> DoctorCheck {
    let path = home.worker_config();
    let shown = path.display().to_string();
    if let Err(error) = fs::symlink_metadata(&path) {
        if error.kind() != std::io::ErrorKind::NotFound {
            return DoctorCheck::worker_config(
                CheckStatus::Fail,
                format!("could not inspect worker.yaml: {error}"),
                WorkerConfigCheck {
                    present: true,
                    path: Some(shown),
                    executors: Vec::new(),
                },
            );
        }
        return DoctorCheck::worker_config(
            CheckStatus::Skipped,
            "worker.yaml is not present",
            WorkerConfigCheck {
                present: false,
                path: Some(shown),
                executors: Vec::new(),
            },
        );
    }
    match WorkerConfig::load(&path) {
        Ok(config) => {
            let executors: Vec<ExecutorCheck> = config
                .executors
                .iter()
                .map(|executor| {
                    let executable = executor
                        .path
                        .clone()
                        .unwrap_or_else(|| executor.default_program());
                    let label = executor.label();
                    match executor.check_executable() {
                        Ok(()) => ExecutorCheck {
                            kind: executor.kind.as_str().to_string(),
                            name: executor.name.clone(),
                            executable: executable.display().to_string(),
                            status: CheckStatus::Ok,
                            detail: format!("{label} executable is available"),
                        },
                        Err(error) => ExecutorCheck {
                            kind: executor.kind.as_str().to_string(),
                            name: executor.name.clone(),
                            executable: executable.display().to_string(),
                            status: CheckStatus::Fail,
                            detail: error.to_string(),
                        },
                    }
                })
                .collect();
            let failures = executors
                .iter()
                .filter(|executor| executor.status == CheckStatus::Fail)
                .count();
            let (status, detail) = if failures == 0 {
                (
                    CheckStatus::Ok,
                    format!("worker.yaml is valid ({} executor(s))", executors.len()),
                )
            } else {
                (
                    CheckStatus::Fail,
                    format!("worker.yaml is valid but {failures} executor(s) are not executable"),
                )
            };
            DoctorCheck::worker_config(
                status,
                detail,
                WorkerConfigCheck {
                    present: true,
                    path: Some(shown),
                    executors,
                },
            )
        }
        Err(error) => DoctorCheck::worker_config(
            CheckStatus::Fail,
            error.to_string(),
            WorkerConfigCheck {
                present: true,
                path: Some(shown),
                executors: Vec::new(),
            },
        ),
    }
}
