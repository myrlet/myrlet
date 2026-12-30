//! Cross-process resilience: FIFO queue auto-dispatch and restart resync replay, over real
//! `hub`, `worker`, and `myrlet` binaries. Scenarios are grouped by recovery surface so each
//! module reads on its own. Tasks follow the durable Round lifecycle: a claim enters
//! `starting`, actual execution opens a Round in `running`, a settled manual execution is
//! `idle`, Close/auto settlement is `closing` then `finished`, and the claim is released only
//! after confirmed Finish.

mod all_in_one;

mod activity_live;
mod credential_mode;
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
mod pull_worker;
mod real_harness;
mod result_boundary;
mod review_fix;
mod scheduled_inbox;
mod sse_shutdown;
mod upgrade_recovery;
mod worker_shim_restart;
