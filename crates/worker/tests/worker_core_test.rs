//! Worker core contracts: idempotent per-Task registration, bounded Progress observation,
//! process lifecycle through the adapter contract, and the flat task directory
//! layout. The topics live in the `worker_core` module tree.

mod support;

mod worker_core {
    mod activity;
    mod adapter;
    mod common;
    mod private_files;
    mod process_group;
    mod task_store;
}
