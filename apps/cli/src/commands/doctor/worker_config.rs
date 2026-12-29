//! `worker.yaml` presence, schema, and Executor executability diagnostics.

use std::fs;

use execution::WorkerConfig;
use protocol::MyrletHome;

use crate::output::doctor::{CheckStatus, DoctorCheck, ExecutorCheck, WorkerConfigCheck};

pub(crate) fn inspect_worker_config(home: &MyrletHome) -> DoctorCheck {
    let path = home.worker_config();
    let mut data = WorkerConfigCheck {
        present: true,
        path: Some(path.display().to_string()),
        executors: Vec::new(),
    };
    if let Err(error) = fs::symlink_metadata(&path) {
        if error.kind() == std::io::ErrorKind::NotFound {
            data.present = false;
            return DoctorCheck::worker_config(
                CheckStatus::Skipped,
                "worker.yaml is not present",
                data,
            );
        }
        return DoctorCheck::worker_config(
            CheckStatus::Fail,
            format!("could not inspect worker.yaml: {error}"),
            data,
        );
    }
    let config = match WorkerConfig::load(&path) {
        Ok(config) => config,
        Err(error) => {
            return DoctorCheck::worker_config(CheckStatus::Fail, error.to_string(), data)
        }
    };
    for executor in &config.executors {
        let executable = executor
            .path
            .clone()
            .unwrap_or_else(|| executor.default_program());
        let (status, detail) = match executor.check_executable() {
            Ok(()) => (
                CheckStatus::Ok,
                format!("{} executable is available", executor.label()),
            ),
            Err(error) => (CheckStatus::Fail, error.to_string()),
        };
        data.executors.push(ExecutorCheck {
            kind: executor.kind.as_str().to_string(),
            name: executor.name.clone(),
            executable: executable.display().to_string(),
            status,
            detail,
        });
    }
    let failures = data
        .executors
        .iter()
        .filter(|executor| executor.status == CheckStatus::Fail)
        .count();
    let (status, detail) = if failures == 0 {
        (
            CheckStatus::Ok,
            format!(
                "worker.yaml is valid ({} executor(s))",
                data.executors.len()
            ),
        )
    } else {
        (
            CheckStatus::Fail,
            format!("worker.yaml is valid but {failures} executor(s) are not executable"),
        )
    };
    DoctorCheck::worker_config(status, detail, data)
}
