//! Worker resource-metric collection, durable spooling, and reporting.
//!
//! Sampling runs on its own task independently of browsers, clients, and Task coordination.
//! It never touches the report loop that carries Progress, Result, Activity, and Finish.

pub mod collect;
pub mod spool;

pub use collect::MetricsCollector;
pub use spool::{MetricsSpool, RecordOutcome, SpoolError};

use std::time::Duration;

/// Configured sampling cadence.
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(10);
/// How often pending samples are offered to the Hub while a connection exists.
pub const FLUSH_INTERVAL: Duration = Duration::from_secs(2);
/// Maximum samples in one report request; bounded independently of the request-body cap.
pub const MAX_REPORT_BATCH: usize = 60;
