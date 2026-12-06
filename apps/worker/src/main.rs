//! Myrlet Worker daemon: outbound WSS client and Hub HTTP Progress/Finish reporter.

use std::process::ExitCode;
use std::time::Duration;

use myrlet_protocol::MyrletHome;
use myrlet_protocol::{InstanceLock, WorkerId};
use myrlet_worker_daemon::credentials::{self, WorkerCredentials};
use myrlet_worker_daemon::{wait_for_shutdown_signal, WorkerConfig, WorkerRuntime};
use tokio::sync::watch;

const USAGE: &str = "usage: worker [run|check-config|pair|credential-import] [options]\npair: read enrollment code from stdin";

/// A missed drain deadline must still be reported as uncertainty, not truncated silently, so
/// the outer guard leaves a short margin past the runtime's own bound. The runtime already
/// records honest uncertainty for any cancellation it could not confirm before its deadline;
/// this margin only covers the log write and task teardown after that deadline.
const SHUTDOWN_GUARD_MARGIN: Duration = Duration::from_secs(2);

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = args.get(1..).unwrap_or_default();
    let result = match args.first().map(String::as_str).unwrap_or("run") {
        "run" => run(options),
        "check-config" => check_config(),
        "pair" => pair(options),
        "credential-import" => import_credential(options),
        other => Err(format!("unknown subcommand {other:?}\n{USAGE}")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("worker: {message}");
            ExitCode::FAILURE
        }
    }
}

/// Default command: run the Worker until `SIGTERM` / `SIGINT`, then drain and stop.
///
/// The runtime owns the whole drain bound: one absolute deadline from `shutdownTimeoutMs`
/// covers both waiting for owned work and the cancellation cleanup. Cleanup only signals and
/// waits; it records no cancellation answer because the Hub never requested one. This outer
/// guard therefore only needs to cover teardown *after* the runtime's bound (log write, task
/// abort), so it expires at `shutdownTimeoutMs + margin` rather than extending the drain itself.
fn run(options: &[String]) -> Result<(), String> {
    if !options.is_empty() {
        return Err(format!("run takes no options\n{USAGE}"));
    }
    let home = owned(MyrletHome::resolve(None))?;
    // Fail closed before any Worker state: a data root that also holds Hub state is refused
    // unless the operator explicitly accepted it. A standalone Worker needs no setting, and
    // a `shared` value on one is inert. The runtime repeats this check before it uses any
    // Hub session, which covers a Hub created under this root while the Worker connected.
    let boundary = owned(myrlet_worker_daemon::boundary::resolve(&home))?;
    if boundary == myrlet_worker_daemon::boundary::Boundary::Shared {
        myrlet_worker_daemon::boundary::warn_shared();
    }
    let config = owned(WorkerConfig::load(&home.worker_config()))?;
    let timeout =
        Duration::from_millis(config.shutdown_timeout_ms()).saturating_add(SHUTDOWN_GUARD_MARGIN);
    let credentials = owned(credentials::load_credentials(&home.worker_credentials()))?;
    let runtime = owned(WorkerRuntime::new(home, config, credentials))?;
    new_runtime()?.block_on(async move {
        let (sender, receiver) = watch::channel(false);
        let signal = async move {
            wait_for_shutdown_signal().await;
            let _ = sender.send(true);
        };
        let worker = runtime.run(receiver);
        tokio::pin!(signal);
        tokio::pin!(worker);
        tokio::select! {
            result = &mut worker => owned(result),
            () = &mut signal => match tokio::time::timeout(timeout, &mut worker).await {
                Ok(result) => owned(result),
                Err(_) => Err("worker shutdown drain exceeded its deadline".to_owned()),
            },
        }
    })
}

/// Validate `worker.yaml` without touching credentials or the network.
fn check_config() -> Result<(), String> {
    let home = owned(MyrletHome::resolve(None))?;
    let config = owned(WorkerConfig::load(&home.worker_config()))?;
    println!(
        "worker: config OK ({} slots, {} capabilities, hub {})",
        config.slots,
        config.capabilities.len(),
        config.hub
    );
    Ok(())
}

fn pair(options: &[String]) -> Result<(), String> {
    if options
        .iter()
        .any(|arg| arg == "--code" || arg.starts_with("--code="))
    {
        return Err("pair reads the enrollment code from stdin, not --code".into());
    }
    let home = owned(MyrletHome::resolve(None))?;
    // Fail closed while a Worker owns this MYRLET_HOME; never write its credential.
    let _lock = owned(InstanceLock::acquire(&home.worker_lock()))?;
    // Pairing may run before `worker.yaml` exists: `--hub-url` alone is then enough, and
    // only Mozilla roots are trusted. When the file exists it supplies the default Hub URL
    // and any extra trust anchors in `hubCaFile`.
    let config_path = home.worker_config();
    let config = if config_path.exists() {
        Some(owned(WorkerConfig::load(&config_path))?)
    } else {
        None
    };
    let hub_url = match option(options, "--hub-url") {
        Some(url) => url,
        None => config
            .as_ref()
            .map(|config| config.hub.clone())
            .ok_or("pair requires --hub-url when worker.yaml does not exist")?,
    };
    let worker_id = option(options, "--worker-id").map(WorkerId::new);
    let ca_file = config.and_then(|config| config.hub_ca_file);
    let mut code = String::new();
    std::io::stdin()
        .read_line(&mut code)
        .map_err(|error| format!("could not read pairing code: {error}"))?;
    let code = code.trim();
    if code.is_empty() {
        return Err("pair requires an enrollment code on stdin".into());
    }
    let issued = new_runtime()?.block_on(credentials::pair_with_hub(
        &hub_url,
        ca_file.as_deref(),
        code,
        worker_id,
        &home.worker_credentials(),
    ));
    println!("worker: paired as {}", owned(issued)?.worker_id);
    Ok(())
}

/// Import an existing credential document from a file or standard input.
fn import_credential(options: &[String]) -> Result<(), String> {
    let json = match option(options, "--file") {
        Some(path) => std::fs::read_to_string(&path).map_err(|error| format!("{path}: {error}"))?,
        None if options.iter().any(|argument| argument == "--stdin") => read_stdin()?,
        None => return Err("credential-import requires --file or --stdin".to_owned()),
    };
    let credentials: WorkerCredentials = serde_json::from_str(&json)
        .map_err(|error| format!("invalid credential document: {error}"))?;
    let home = owned(MyrletHome::resolve(None))?;
    let _lock = owned(InstanceLock::acquire(&home.worker_lock()))?;
    owned(credentials::save_credentials(
        &home.worker_credentials(),
        &credentials,
    ))?;
    println!("worker: imported credential for {}", credentials.worker_id);
    Ok(())
}

fn read_stdin() -> Result<String, String> {
    use std::io::Read;
    let mut text = String::new();
    std::io::stdin()
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    Ok(text)
}

fn owned<T>(result: Result<T, impl std::fmt::Display>) -> Result<T, String> {
    result.map_err(|error| error.to_string())
}

fn new_runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())
}

fn option(options: &[String], name: &str) -> Option<String> {
    options
        .iter()
        .position(|argument| argument == name)
        .and_then(|index| options.get(index + 1))
        .cloned()
}
