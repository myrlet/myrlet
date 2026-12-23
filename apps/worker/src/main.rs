//! Myrlet Worker daemon: local execution driven over the `worker-sdk` Hub session.

use std::process::ExitCode;
use std::time::Duration;

use execution::WorkerConfig;
use protocol::MyrletHome;
use tokio::sync::watch;
use worker::{wait_for_shutdown_signal, WorkerRuntime};
use worker_sdk::credentials;

const USAGE: &str = "usage: worker";

/// A missed drain deadline must still be reported as uncertainty, not truncated silently, so
/// the outer guard leaves a short margin past the runtime's own bound. The runtime already
/// records honest uncertainty for any cancellation it could not confirm before its deadline;
/// this margin only covers the log write and task teardown after that deadline.
const SHUTDOWN_GUARD_MARGIN: Duration = Duration::from_secs(2);

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("shim") {
        return match execution::shim::run_cli(&args[1..]) {
            Ok(code) => code,
            Err(message) => {
                eprintln!("worker shim: {message}");
                ExitCode::FAILURE
            }
        };
    }
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let result = match args.as_slice() {
        // Bare `worker` is the sole supported daemon startup; every argument is rejected so
        // a stale invocation such as the removed `worker run` alias fails loudly.
        [] => run().map(|()| ExitCode::SUCCESS),
        [command, ..] => Err(format!("unknown command {command:?}\n{USAGE}")),
    };
    match result {
        Ok(code) => code,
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
fn run() -> Result<(), String> {
    let home = owned(MyrletHome::resolve(None))?;
    // Fail closed before any Worker state: a data root that also holds Hub state is refused
    // unless the operator explicitly accepted it. A standalone Worker needs no setting, and
    // a `shared` value on one is inert. The runtime repeats this check before it uses any
    // Hub session, which covers a Hub created under this root while the Worker connected.
    let boundary = owned(worker::boundary::resolve(&home))?;
    if boundary == worker::boundary::Boundary::Shared {
        worker::boundary::warn_shared();
    }
    let config = owned(WorkerConfig::load(&home.worker_config()))?;
    let credentials = owned(credentials::load_credentials(
        &home.worker_credentials(),
        &config.hub,
    ))?;
    let runtime = owned(WorkerRuntime::new(home, config, credentials))?;
    let executor = new_runtime()?;
    let result = executor.block_on(async move {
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
            () = &mut signal => {
                let timeout = Duration::from_millis(runtime.shutdown_timeout_ms())
                    .saturating_add(SHUTDOWN_GUARD_MARGIN);
                match tokio::time::timeout(timeout, &mut worker).await {
                    Ok(result) => owned(result),
                    Err(_) => Err("worker shutdown drain exceeded its deadline".to_owned()),
                }
            }
        }
    });
    executor.shutdown_background();
    result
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
