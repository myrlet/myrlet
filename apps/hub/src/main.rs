//! Myrlet Hub daemon (HTTP/SSE control plane and Worker WSS server).

use std::process::ExitCode;

use myrlet_hub::{serve, HubConfig};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();
    let config = match HubConfig::from_env() {
        Ok(config) => config,
        Err(error) => return fail("invalid hub configuration", &error),
    };
    match serve(config).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => fail("hub stopped with an error", &error),
    }
}

/// Report a fatal startup/serving failure on stderr, so it stays visible with logging off.
fn fail(message: &str, error: &impl std::fmt::Display) -> ExitCode {
    tracing::error!(%error, "{message}");
    eprintln!("hub: {error}");
    ExitCode::FAILURE
}
