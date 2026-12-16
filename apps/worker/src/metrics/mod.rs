//! Resource collection is independent of Task reporting.
mod collect;
#[cfg(target_os = "macos")]
mod macos;
pub use collect::MetricsCollector;
