//! Worker-local setup that must work before the daemon starts.

use std::io::{Read, Write};

use execution::WorkerConfig;
use protocol::{InstanceLock, MyrletHome, WorkerCredentials};
use worker_sdk::credentials;

use super::credential::resolve_home;
use super::{parse_worker_id, render, Env};
use crate::CliError;

pub(super) fn check_config<W: Write>(
    env: &Env<'_>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let home = resolve_worker_home(env)?;
    let config = WorkerConfig::load(&home.worker_config()).map_err(runtime)?;
    config.check_executables().map_err(runtime)?;
    let hub = config.hub;
    let slots = config.slots;
    let capabilities = config.capabilities.len();
    let receipt = serde_json::json!({
        "ok": true,
        "hub": hub.clone(),
        "slots": slots,
        "capabilities": capabilities,
    });
    render(stdout, &receipt, json, |out| {
        writeln!(
            out,
            "Worker config OK ({} slots, {} capabilities, hub {})",
            slots, capabilities, hub
        )
    })
}

pub(super) async fn pair<W: Write, E: Write>(
    env: &Env<'_>,
    hub_url: Option<String>,
    worker_id: Option<String>,
    json: bool,
    stdout: &mut W,
    stderr: &mut E,
) -> Result<(), CliError> {
    let home = resolve_worker_home(env)?;
    // Fail closed while a Worker owns this MYRLET_HOME; never write its credential.
    let _lock = InstanceLock::acquire(&home.worker_lock()).map_err(runtime)?;
    let config_path = home.worker_config();
    let config = if config_path.exists() {
        Some(WorkerConfig::load(&config_path).map_err(runtime)?)
    } else {
        None
    };
    let hub_url = match hub_url {
        Some(url) => url,
        None => config
            .as_ref()
            .map(|config| config.hub.clone())
            .ok_or_else(|| {
                CliError::Usage(
                    "pair requires --hub-url when worker.yaml does not exist".to_string(),
                )
            })?,
    };
    let worker_id = worker_id.as_deref().map(parse_worker_id).transpose()?;
    let ca_file = config.and_then(|config| config.hub_ca_file);
    // The daemon logs this through tracing, but the CLI installs no subscriber, so without
    // this the warning would be silently lost. It goes to `stderr` before the code is read
    // or sent, so `--json` stdout stays one result object and neither the code nor a
    // credential is ever printed.
    if let Some(warning) = worker_sdk::tls::plaintext_hub_warning(&hub_url) {
        writeln!(stderr, "{}", crate::output::sanitize_terminal(warning))
            .map_err(|error| CliError::Runtime(error.to_string()))?;
    }
    let code = read_pairing_code()?;
    let issued = credentials::pair_with_hub(
        &hub_url,
        ca_file.as_deref(),
        &code,
        worker_id,
        &home.worker_credentials(),
    )
    .await
    .map_err(runtime)?;
    let receipt = serde_json::json!({ "workerId": issued.worker_id.clone() });
    render(stdout, &receipt, json, |out| {
        writeln!(out, "Paired as {}", issued.worker_id)
    })
}

pub(super) fn import<W: Write>(
    env: &Env<'_>,
    file: Option<String>,
    stdin: bool,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let text = match (file, stdin) {
        (Some(path), false) => std::fs::read_to_string(&path)
            .map_err(|error| CliError::Runtime(format!("{path}: {error}")))?,
        (None, true) => read_stdin()?,
        _ => {
            return Err(CliError::Usage(
                "import worker requires exactly one of --file or --stdin".to_string(),
            ))
        }
    };
    let credentials: WorkerCredentials = serde_json::from_str(&text)
        .map_err(|error| CliError::Runtime(format!("invalid credential document: {error}")))?;
    let home = resolve_worker_home(env)?;
    let _lock = InstanceLock::acquire(&home.worker_lock()).map_err(runtime)?;
    let path = home.worker_config();
    let hub = if path.exists() {
        WorkerConfig::load(&path).map_err(runtime)?.hub
    } else {
        env.hub_url.to_owned()
    };
    credentials::save_credentials(&home.worker_credentials(), &credentials, &hub)
        .map_err(runtime)?;
    let receipt = serde_json::json!({ "workerId": credentials.worker_id.clone() });
    render(stdout, &receipt, json, |out| {
        writeln!(out, "Imported credential for {}", credentials.worker_id)
    })
}

pub(super) fn resolve_worker_home(env: &Env<'_>) -> Result<MyrletHome, CliError> {
    let home = env.home.ok_or_else(|| {
        CliError::Usage("this Worker setup command requires MYRLET_HOME".to_string())
    })?;
    resolve_home(home)
}

fn read_pairing_code() -> Result<String, CliError> {
    let mut code = String::new();
    std::io::stdin()
        .read_line(&mut code)
        .map_err(|error| CliError::Runtime(format!("could not read pairing code: {error}")))?;
    let code = code.trim();
    if code.is_empty() {
        return Err(CliError::Usage(
            "pair requires an enrollment code on stdin".to_string(),
        ));
    }
    Ok(code.to_string())
}

fn read_stdin() -> Result<String, CliError> {
    let mut text = String::new();
    std::io::stdin()
        .read_to_string(&mut text)
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    Ok(text)
}

pub(super) fn runtime(error: impl std::fmt::Display) -> CliError {
    CliError::Runtime(error.to_string())
}
