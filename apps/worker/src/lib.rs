//! Myrlet Worker daemon library: the execution-boundary check, WSS transport, Hub HTTP
//! reporting, resource metrics, and the runtime that ties them together.
//!
//! Worker configuration, credentials, verified TLS, the local Task store, and the Executor
//! adapters belong to the `execution` crate; this crate drives them and is the only owner of
//! the Hub session.

pub mod boundary;
mod metrics;
pub mod reporting;
pub mod runtime;
pub mod wss;

pub use runtime::{wait_for_shutdown_signal, RuntimeError, WorkerRuntime};

use protocol::now_ms;
