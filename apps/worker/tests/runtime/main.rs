//! One Worker integration-test binary. The modules group scenarios by topic, so each file
//! reads on its own while sharing the stub Hub and home fixtures in `support`.

mod shutdown_drain;
mod support;
mod worker_activity_budget;
mod worker_adapter_lifecycle;
mod worker_archive;
mod worker_boundary;
mod worker_config_reload;
mod worker_control;
mod worker_daemon;
mod worker_deliverable_commands;
mod worker_fresh_session;
mod worker_manual_completion;
mod worker_metrics_stall;
mod worker_progress;
mod worker_recovery;
mod worker_result_intent;
mod worker_retention;
mod worker_session;
mod worker_space_prompt;
mod wss_tls;
