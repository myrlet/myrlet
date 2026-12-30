//! One Worker integration-test binary. The modules group scenarios by topic, so each file
//! reads on its own while sharing the stub Hub and home fixtures in `support`.

mod shutdown_drain;
mod support;
mod worker_activity_budget;
mod worker_adapter_lifecycle;
mod worker_admission_crash;
mod worker_archive;
mod worker_boundary;
mod worker_cancel;
mod worker_control;
mod worker_crash_recovery;
mod worker_daemon;
mod worker_deliverable_commands;
mod worker_fresh_session;
mod worker_manual_completion;
mod worker_progress;
mod worker_reconciliation;
mod worker_recovery;
mod worker_report_isolation;
mod worker_result_intent;
mod worker_retention;
mod worker_round_tool_metrics;
mod worker_session;
mod worker_shim_recovery;
mod worker_slot_avoidance;
mod worker_space_prompt;
