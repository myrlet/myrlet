//! Myrlet Worker daemon library: configuration, credentials, verified TLS, WSS transport,
//! Hub HTTP reporting, and the runtime that ties them together.

pub mod boundary;
pub mod metrics;
pub mod reporting;
pub mod runtime;
pub mod wss;

pub use execution::{build_http_client, build_tls_config, hub_ws_url, TlsError};
pub use execution::{config, credentials, tls};
pub use execution::{
    ConfigError, CredentialsError, ExecutorConfig, WorkerConfig, WorkerCredentials,
};
pub use reporting::{HubReporter, ReportError};
pub use runtime::{wait_for_shutdown_signal, RuntimeError, WorkerRuntime};
pub use wss::WssError;

/// Wall-clock milliseconds since the Unix epoch, shared with the Hub binary.
pub use protocol::now_ms;
