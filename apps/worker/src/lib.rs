//! Myrlet Worker daemon library: the execution-boundary check, resource metrics, and the
//! runtime that ties local execution to the Hub session.
//!
//! Worker↔Hub transport, verified TLS, credential pairing, and HTTP reporting belong to the
//! `worker-sdk` crate. Worker configuration, the local Task store, and the Executor adapters
//! belong to `execution`. This crate drives both and is the only owner of the Hub session
//! and the execution lifecycle.

pub mod boundary;
mod metrics;
pub mod runtime;

pub use runtime::{wait_for_shutdown_signal, RuntimeError, WorkerRuntime};

use protocol::now_ms;
