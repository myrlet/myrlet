//! `SIGHUP` is process-wide, so configuration reload tests live in their own test binary.

#![cfg(unix)]

#[allow(dead_code, unused_imports)]
#[path = "../runtime/support/mod.rs"]
mod support;

mod worker_reload;
