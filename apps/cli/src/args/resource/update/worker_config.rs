//! Local `worker-config` update flags, parsing, and resolution.

use clap::Args;
use protocol::ExecutorKind;

use super::UpdateArgs;
use crate::args::locator::capability_name;
use crate::args::{
    usage, UpdateCommand, WorkerConfigExecutor, WorkerConfigExecutorModels, WorkerConfigUpdate,
};
use crate::CliError;

/// `update worker-config` flags, kept in their own Args group.
#[derive(Args)]
pub(crate) struct WorkerConfigUpdateArgs {
    /// Slot count (0..=256)
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u16).range(0..=256), help_heading = "Worker config")]
    slots: Option<u16>,
    /// Add one capability (repeatable)
    #[arg(long = "add-capability", value_name = "NAME", value_parser = capability_name, help_heading = "Worker config")]
    add_capabilities: Vec<String>,
    /// Remove one capability (repeatable)
    #[arg(long = "remove-capability", value_name = "NAME", value_parser = capability_name, help_heading = "Worker config")]
    remove_capabilities: Vec<String>,
    /// Add an Executor by kind, acp:<alias>, or acp alias (repeatable)
    #[arg(
        long = "add-executor",
        value_name = "EXECUTOR",
        help_heading = "Worker config"
    )]
    add_executors: Vec<String>,
    /// Remove an Executor by kind, acp:<alias>, or acp alias (repeatable)
    #[arg(
        long = "remove-executor",
        value_name = "EXECUTOR",
        help_heading = "Worker config"
    )]
    remove_executors: Vec<String>,
    /// Replace one Executor's models as EXECUTOR=MODEL[,MODEL...] (repeatable)
    #[arg(
        long = "set-executor-models",
        value_name = "EXECUTOR=MODELS",
        help_heading = "Worker config"
    )]
    set_executor_models: Vec<String>,
}

pub(crate) fn flags(args: &WorkerConfigUpdateArgs) -> [(&'static str, bool); 6] {
    [
        ("--slots", args.slots.is_some()),
        ("--add-capability", !args.add_capabilities.is_empty()),
        ("--remove-capability", !args.remove_capabilities.is_empty()),
        ("--add-executor", !args.add_executors.is_empty()),
        ("--remove-executor", !args.remove_executors.is_empty()),
        (
            "--set-executor-models",
            !args.set_executor_models.is_empty(),
        ),
    ]
}

impl UpdateArgs {
    pub(crate) fn resolve_worker_config(self) -> Result<UpdateCommand, CliError> {
        let replace_capabilities = self.task.capabilities.clone();
        if replace_capabilities.is_some()
            && (!self.worker_config.add_capabilities.is_empty()
                || !self.worker_config.remove_capabilities.is_empty())
        {
            return Err(usage(
                "--capability cannot be combined with --add-capability or --remove-capability",
            ));
        }
        if self.worker_config.slots.is_none()
            && replace_capabilities.is_none()
            && self.worker_config.add_capabilities.is_empty()
            && self.worker_config.remove_capabilities.is_empty()
            && self.worker_config.add_executors.is_empty()
            && self.worker_config.remove_executors.is_empty()
            && self.worker_config.set_executor_models.is_empty()
        {
            return Err(usage(
                "update worker-config requires at least one of --slots, --capability, \
                         --add-capability, --remove-capability, --add-executor, \
                         --remove-executor, or --set-executor-models",
            ));
        }
        let add_executors = self
            .worker_config
            .add_executors
            .iter()
            .map(|raw| parse_worker_config_executor(raw))
            .collect::<Result<Vec<_>, _>>()?;
        let remove_executors = self
            .worker_config
            .remove_executors
            .iter()
            .map(|raw| parse_worker_config_executor(raw))
            .collect::<Result<Vec<_>, _>>()?;
        let set_executor_models = self
            .worker_config
            .set_executor_models
            .iter()
            .map(|raw| parse_worker_config_executor_models(raw))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(UpdateCommand::WorkerConfig(WorkerConfigUpdate {
            slots: self.worker_config.slots,
            replace_capabilities,
            add_capabilities: self.worker_config.add_capabilities,
            remove_capabilities: self.worker_config.remove_capabilities,
            add_executors,
            remove_executors,
            set_executor_models,
        }))
    }
}

fn parse_worker_config_executor(raw: &str) -> Result<WorkerConfigExecutor, CliError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(usage("executor must not be blank"));
    }
    if let Some((kind_raw, alias)) = raw.split_once(':') {
        let kind = ExecutorKind::parse(kind_raw).ok_or_else(|| {
            usage(format!(
                "executor kind must be claude, codex, pi, acp, or process, got {kind_raw:?}"
            ))
        })?;
        if kind != ExecutorKind::Acp {
            return Err(usage(format!(
                "only acp executors accept a name alias, got kind {kind_raw:?}"
            )));
        }
        if !protocol::is_executor_name(alias) {
            return Err(usage(format!(
                "an acp executor alias must match [a-z0-9][a-z0-9-]* (at most 32 characters), got {alias:?}"
            )));
        }
        return Ok(WorkerConfigExecutor {
            kind,
            name: Some(alias.to_owned()),
        });
    }
    if let Some(kind) = ExecutorKind::parse(raw) {
        return Ok(WorkerConfigExecutor { kind, name: None });
    }
    if protocol::is_executor_name(raw) {
        return Ok(WorkerConfigExecutor {
            kind: ExecutorKind::Acp,
            name: Some(raw.to_owned()),
        });
    }
    Err(usage(format!(
        "executor must be a kind (claude, codex, pi, acp, process), acp:<alias>, or a valid acp alias, got {raw:?}"
    )))
}

fn parse_worker_config_executor_models(raw: &str) -> Result<WorkerConfigExecutorModels, CliError> {
    let (target, models) = raw
        .split_once('=')
        .ok_or_else(|| usage("--set-executor-models must use EXECUTOR=MODEL[,MODEL...]"))?;
    let executor = parse_worker_config_executor(target)?;
    let models = if models.is_empty() {
        Vec::new()
    } else {
        models
            .split(',')
            .map(|model| {
                let model = model.trim();
                if model.is_empty() {
                    Err(usage("--set-executor-models model names must not be blank"))
                } else {
                    Ok(model.to_owned())
                }
            })
            .collect::<Result<Vec<_>, _>>()?
    };
    Ok(WorkerConfigExecutorModels { executor, models })
}
