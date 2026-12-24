//! Local `$MYRLET_HOME/worker/worker.yaml` inspection and editing (`show/update
//! worker-config`). These commands are offline: they never read credentials or contact
//! the Hub.

use std::io::Write;

use execution::{ExecutorConfig, WorkerConfig};

use super::worker_setup::{resolve_worker_home, runtime};
use super::{render, Env};
use crate::args::{WorkerConfigExecutor, WorkerConfigExecutorModels, WorkerConfigUpdate};
use crate::CliError;

pub(super) fn show<W: Write>(env: &Env<'_>, json: bool, stdout: &mut W) -> Result<(), CliError> {
    let home = resolve_worker_home(env)?;
    let path = home.worker_config();
    let config = WorkerConfig::load(&path).map_err(runtime)?;
    let yaml = config.to_yaml().map_err(runtime)?;
    render(stdout, &config, json, |out| out.write_all(yaml.as_bytes()))
}

pub(super) fn update<W: Write>(
    env: &Env<'_>,
    update: WorkerConfigUpdate,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let home = resolve_worker_home(env)?;
    let path = home.worker_config();
    let mut config = WorkerConfig::load(&path).map_err(runtime)?;
    apply(&mut config, update)?;
    // Match `myrlet check config`: structural validation plus the local Executable
    // preflight before atomically replacing the file.
    config.validate().map_err(runtime)?;
    config.check_executables().map_err(runtime)?;
    config.write_atomic(&path).map_err(runtime)?;
    let receipt = serde_json::json!({
        "ok": true,
        "path": path.display().to_string(),
        "hub": &config.hub,
        "slots": config.slots,
        "capabilities": &config.capabilities,
        "executors": &config.executors,
    });
    render(stdout, &receipt, json, |out| {
        writeln!(
            out,
            "Updated worker configuration at {} ({} slot(s), {} capability(ies), {} executor(s))",
            path.display(),
            config.slots,
            config.capabilities.len(),
            config.executors.len()
        )
    })
}

fn apply(config: &mut WorkerConfig, update: WorkerConfigUpdate) -> Result<(), CliError> {
    if let Some(slots) = update.slots {
        config.slots = slots;
    }
    if let Some(capabilities) = update.replace_capabilities {
        config.capabilities = capabilities;
    }
    for name in &update.remove_capabilities {
        let before = config.capabilities.len();
        config.capabilities.retain(|capability| capability != name);
        if config.capabilities.len() == before {
            return Err(CliError::Runtime(format!(
                "capability {name:?} is not configured in worker.yaml"
            )));
        }
    }
    for name in update.add_capabilities {
        if !config.capabilities.contains(&name) {
            config.capabilities.push(name);
        }
    }
    for target in &update.remove_executors {
        let index = find_executor(config, target).ok_or_else(|| {
            CliError::Runtime(format!(
                "executor {} is not configured in worker.yaml",
                executor_label(target)
            ))
        })?;
        config.executors.remove(index);
    }
    for target in update.add_executors {
        if find_executor(config, &target).is_some() {
            return Err(CliError::Runtime(format!(
                "executor {} is already configured in worker.yaml",
                executor_label(&target)
            )));
        }
        config.executors.push(ExecutorConfig {
            kind: target.kind,
            name: target.name,
            path: None,
            args: None,
            models: Vec::new(),
        });
    }
    for WorkerConfigExecutorModels { executor, models } in update.set_executor_models {
        let index = find_executor(config, &executor).ok_or_else(|| {
            CliError::Runtime(format!(
                "executor {} is not configured in worker.yaml",
                executor_label(&executor)
            ))
        })?;
        config.executors[index].models = models;
    }
    Ok(())
}

fn find_executor(config: &WorkerConfig, target: &WorkerConfigExecutor) -> Option<usize> {
    config
        .executors
        .iter()
        .position(|executor| executor.kind == target.kind && executor.name == target.name)
}

fn executor_label(target: &WorkerConfigExecutor) -> String {
    match &target.name {
        Some(name) => format!("{} ({name})", target.kind.as_str()),
        None => target.kind.as_str().to_owned(),
    }
}
