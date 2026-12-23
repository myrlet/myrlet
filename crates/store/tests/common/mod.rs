//! Shared fixtures for the standalone in-memory store test binaries.
//!
//! Every top-level file under `tests/` is its own Cargo test binary, so each pulls this
//! module tree in with `#[path = "common/mod.rs"] mod common;`. Task fixtures live in
//! [`task`], Worker and pairing fixtures in [`worker`]. A given binary uses only the
//! subset it needs, so the module keeps `#![allow(dead_code)]`; avoid adding a generic
//! fixture framework here.
#![allow(dead_code)]

pub mod archive;
pub mod rounds;
pub mod space;
pub mod task;
pub mod worker;

pub const T0: i64 = 1_764_070_000_000;
