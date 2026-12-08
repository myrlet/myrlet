//! Drain tests live in their own test binary: `SIGUSR1` is process-wide, so raising it in a
//! binary that also runs other Worker tests would drain their Workers as well.

#[allow(dead_code, unused_imports)]
#[path = "../runtime/support/mod.rs"]
mod support;

#[path = "../runtime/worker_drain.rs"]
mod worker_drain;
