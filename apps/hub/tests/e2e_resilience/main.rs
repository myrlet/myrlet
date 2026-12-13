//! Cross-process resilience: FIFO queue auto-dispatch and restart resync replay, over real
//! `hub`, `worker`, and `myrlet` binaries. Scenarios are grouped by recovery surface so each
//! module reads on its own.

mod all_in_one;

mod activity_live;
mod dispatch;
mod download;
mod e2e_process;
mod fixtures;
mod harness;
/// The shared HTTP/SSE Harness from the integration-test `common` module. The SSE reader
/// is reused here rather than copied into this binary.
#[path = "../common/mod.rs"]
mod hub_common;
mod idempotency;
mod lock;
mod long_task;
mod metrics;
mod owner_loop;
mod progress;
mod real_harness;
mod result_boundary;
mod scheduled_inbox;
mod sse_shutdown;
