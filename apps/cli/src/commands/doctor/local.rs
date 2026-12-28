//! Local `MYRLET_HOME` permissions, Worker config, and local-data diagnostics.

use std::path::Path;

use protocol::MyrletHome;

use super::super::credential::resolve_home;
use super::super::Env;
use super::cli_message;
use super::paths::{inspect_optional_path, inspect_path};
use super::storage::{
    directory_size, disk_capacity, disk_is_critically_low, file_size_if_present, format_bytes,
    sidecar_path, wal_exceeds_threshold, SQLITE_WAL_WARN_BYTES,
};
use super::worker_config::inspect_worker_config;
use crate::output::doctor::{
    CheckStatus, DoctorCheck, HomePermissionsCheck, LocalDataCheck, WorkerConfigCheck,
};

pub(crate) fn local_checks(env: &Env<'_>) -> (DoctorCheck, DoctorCheck, DoctorCheck) {
    let Some(raw_home) = env.home else {
        return (
            DoctorCheck::home_permissions(
                CheckStatus::Skipped,
                "MYRLET_HOME is not set",
                HomePermissionsCheck {
                    path: None,
                    entries: Vec::new(),
                },
            ),
            DoctorCheck::worker_config(
                CheckStatus::Skipped,
                "MYRLET_HOME is not set",
                WorkerConfigCheck {
                    present: false,
                    path: None,
                    executors: Vec::new(),
                },
            ),
            DoctorCheck::local_data(
                CheckStatus::Skipped,
                "MYRLET_HOME is not set",
                LocalDataCheck::default(),
            ),
        );
    };
    let home = match resolve_home(raw_home) {
        Ok(home) => home,
        Err(error) => {
            let message = cli_message(error);
            return (
                DoctorCheck::home_permissions(
                    CheckStatus::Fail,
                    message.clone(),
                    HomePermissionsCheck {
                        path: Some(raw_home.to_string()),
                        entries: Vec::new(),
                    },
                ),
                DoctorCheck::worker_config(
                    CheckStatus::Skipped,
                    format!("MYRLET_HOME is invalid: {message}"),
                    WorkerConfigCheck {
                        present: false,
                        path: None,
                        executors: Vec::new(),
                    },
                ),
                DoctorCheck::local_data(
                    CheckStatus::Skipped,
                    format!("MYRLET_HOME is invalid: {message}"),
                    LocalDataCheck::default(),
                ),
            );
        }
    };
    (
        inspect_home(&home),
        inspect_worker_config(&home),
        inspect_local_data(&home),
    )
}

fn inspect_home(home: &MyrletHome) -> DoctorCheck {
    let mut entries = Vec::new();
    entries.push(inspect_path(home.root(), "dir", "0700", true));
    for (path, kind, expected) in [
        (home.worker_dir(), "dir", "0700"),
        (home.worker_tasks_dir(), "dir", "0700"),
        (home.admin_credentials(), "file", "0600"),
        (home.worker_credentials(), "file", "0600"),
        (home.worker_config(), "file", "0600"),
    ] {
        if let Some(entry) = inspect_optional_path(&path, kind, expected) {
            entries.push(entry);
        }
    }
    let status = entries
        .iter()
        .fold(CheckStatus::Ok, |status, entry| status.worst(entry.status));
    let detail = match status {
        CheckStatus::Ok => "all present paths are owner-only".to_string(),
        CheckStatus::Warn if entries.iter().any(|entry| !entry.present) => {
            "one or more paths are missing or accessible by group or others".to_string()
        }
        CheckStatus::Warn => "one or more paths are accessible by group or others".to_string(),
        CheckStatus::Fail => {
            "one or more managed paths failed the ownership, type, or mode check".to_string()
        }
        CheckStatus::Skipped => "no paths inspected".to_string(),
    };
    DoctorCheck::home_permissions(
        status,
        detail,
        HomePermissionsCheck {
            path: Some(home.root().display().to_string()),
            entries,
        },
    )
}

fn inspect_local_data(home: &MyrletHome) -> DoctorCheck {
    let home_path = home.root().display().to_string();
    let hub_dir = home
        .hub_database()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| home.root().join("hub"));
    let hub_data = match directory_size(&hub_dir) {
        Ok(size) => size,
        Err(reason) => return failed_local_data(home_path, reason),
    };
    let worker_data = match directory_size(&home.worker_tasks_dir()) {
        Ok(size) => size,
        Err(reason) => return failed_local_data(home_path, reason),
    };
    let database_path = home.hub_database();
    let database_bytes = match file_size_if_present(&database_path) {
        Ok(size) => size,
        Err(reason) => return failed_local_data(home_path, reason),
    };
    let wal_bytes = if database_bytes.is_some() {
        match file_size_if_present(&sidecar_path(&database_path, "-wal")) {
            Ok(size) => Some(size.unwrap_or(0)),
            Err(reason) => return failed_local_data(home_path, reason),
        }
    } else {
        None
    };
    let data_bytes = hub_data
        .unwrap_or(0)
        .saturating_add(worker_data.unwrap_or(0));
    if database_bytes.is_none() && data_bytes == 0 {
        return DoctorCheck::local_data(
            CheckStatus::Skipped,
            "no local Hub database or Worker task data under MYRLET_HOME",
            LocalDataCheck {
                path: Some(home_path),
                hub_data_bytes: hub_data,
                worker_data_bytes: worker_data,
                ..LocalDataCheck::default()
            },
        );
    }

    let (total_disk_bytes, free_disk_bytes) = disk_capacity(home.root());
    let mut issues = Vec::new();
    if wal_bytes.is_some_and(wal_exceeds_threshold) {
        issues.push(format!(
            "SQLite WAL exceeds {} threshold",
            format_bytes(SQLITE_WAL_WARN_BYTES)
        ));
    }
    if disk_is_critically_low(free_disk_bytes, total_disk_bytes) {
        issues.push("free disk space is critically low".to_string());
    }
    let status = if issues.is_empty() {
        CheckStatus::Ok
    } else {
        CheckStatus::Warn
    };

    let mut breakdown = Vec::new();
    if let Some(bytes) = hub_data {
        breakdown.push(format!("Hub {}", format_bytes(bytes)));
    }
    if let Some(bytes) = worker_data {
        breakdown.push(format!("Worker {}", format_bytes(bytes)));
    }
    let breakdown = if breakdown.is_empty() {
        "no local data directories".to_string()
    } else {
        breakdown.join(", ")
    };
    let mut detail = format!("local data uses {} ({breakdown})", format_bytes(data_bytes));
    match database_bytes {
        Some(database_bytes) => detail.push_str(&format!(
            "; hub.sqlite is {}, WAL is {}",
            format_bytes(database_bytes),
            format_bytes(wal_bytes.unwrap_or(0))
        )),
        None => detail.push_str("; no local Hub database, so SQLite/WAL size was skipped"),
    }
    if let Some(free) = free_disk_bytes {
        match total_disk_bytes {
            Some(total) => detail.push_str(&format!(
                "; disk free is {} of {}",
                format_bytes(free),
                format_bytes(total)
            )),
            None => detail.push_str(&format!("; disk free is {}", format_bytes(free))),
        }
    }
    if !issues.is_empty() {
        detail.push_str(&format!("; {}", issues.join("; ")));
    }

    DoctorCheck::local_data(
        status,
        detail,
        LocalDataCheck {
            path: Some(home_path),
            hub_data_bytes: hub_data,
            worker_data_bytes: worker_data,
            data_bytes: Some(data_bytes),
            database_bytes,
            wal_bytes,
            wal_threshold_bytes: database_bytes.map(|_| SQLITE_WAL_WARN_BYTES),
            free_disk_bytes,
            total_disk_bytes,
        },
    )
}

fn failed_local_data(home_path: String, detail: String) -> DoctorCheck {
    DoctorCheck::local_data(
        CheckStatus::Fail,
        detail,
        LocalDataCheck {
            path: Some(home_path),
            ..LocalDataCheck::default()
        },
    )
}
