//! Myrlet Worker daemon library: configuration, credentials, verified TLS, WSS transport,
//! Hub HTTP reporting, and the runtime that ties them together.

pub mod boundary;
pub mod config;
pub mod credentials;
pub mod metrics;
pub mod reporting;
pub mod runtime;
pub mod tls;
pub mod wss;

pub use config::{ConfigError, ExecutorConfig, WorkerConfig};
pub use credentials::{CredentialsError, WorkerCredentials};
pub use reporting::{HubReporter, ReportError};
pub use runtime::{wait_for_shutdown_signal, RuntimeError, WorkerRuntime};
pub use tls::{build_http_client, build_tls_config, hub_ws_url, TlsError};
pub use wss::WssError;

/// Wall-clock milliseconds since the Unix epoch, shared with the Hub binary.
pub use myrlet_protocol::now_ms;
