//! Self-driven pull-Worker lifecycle over direct Hub HTTP (no local Worker socket).
//!
//! The CLI keeps the per-Task record in the canonical `worker/tasks/<taskId>/task.json`
//! layout, so `claim`, `progress`, `result`, `attach`, `link`, `finish`, `fail`, and
//! `settle` work as separate processes without a resident `myrlet-worker` daemon.

mod cli;
mod deliverables;
mod lifecycle;
mod local;
mod progress;
mod result;
mod setup;

pub(super) use cli::{run_claim, run_settle};
pub(super) use deliverables::{attach, link};
pub(super) use lifecycle::{claim, settle, SettleOutcome};
pub(super) use local::execute_local_direct;
pub(super) use progress::report_progress_steps;
pub(super) use result::report_result;
