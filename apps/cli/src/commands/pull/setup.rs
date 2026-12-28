//! Shared direct-HTTP setup, locking, and local record accessors.

use std::path::Path;

use execution::{LocalTaskRecord, TaskStore};
use protocol::{InstanceLock, MyrletHome, TaskId};
use worker_sdk::reporting::ReportError;
use worker_sdk::setup::HubEndpoint;

use super::super::credential::resolve_home;
use super::super::Env;
use crate::CliError;

pub(crate) fn report_error(error: ReportError) -> CliError {
    CliError::Runtime(error.to_string())
}

pub(crate) fn worker_home(env: &Env<'_>) -> Result<MyrletHome, CliError> {
    let home = env.home.ok_or_else(|| {
        CliError::Usage(
            "direct Worker HTTP mode needs MYRLET_HOME with worker/credentials.json".to_owned(),
        )
    })?;
    resolve_home(home)
}

pub(crate) fn endpoint(env: &Env<'_>, home: &MyrletHome) -> Result<HubEndpoint, CliError> {
    HubEndpoint::from_credentials_file(
        env.hub_url,
        &home.worker_credentials(),
        env.hub_ca_file.map(Path::new),
    )
    .map_err(|error| CliError::Runtime(error.to_string()))
}

/// Open the direct-HTTP endpoint while holding the same per-Worker lock as the resident
/// Worker. Every direct write, including stdio MCP Worker tools, must keep this guard alive
/// across local persistence and the complete Hub request.
pub(crate) fn setup_locked(
    env: &Env<'_>,
) -> Result<(InstanceLock, MyrletHome, HubEndpoint), CliError> {
    let home = worker_home(env)?;
    let lock = InstanceLock::acquire(&home.worker_lock())
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    let endpoint = endpoint(env, &home)?;
    Ok((lock, home, endpoint))
}

pub(crate) fn open_store(home: &MyrletHome) -> Result<TaskStore, CliError> {
    TaskStore::open(home.worker_tasks_dir()).map_err(|error| CliError::Runtime(error.to_string()))
}

pub(crate) fn local_record(
    store: &TaskStore,
    task_id: &TaskId,
) -> Result<LocalTaskRecord, CliError> {
    store.get(task_id).ok_or_else(|| {
        CliError::Runtime(format!(
            "no local Task record for {task_id}; run `myrlet claim` first"
        ))
    })
}

pub(crate) fn next_stamp(previous: Option<i64>, now: i64) -> i64 {
    previous.map_or(now, |previous| now.max(previous.saturating_add(1)))
}
