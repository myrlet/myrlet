//! End-to-end CLI behavior against an in-process axum Hub stub.
//!
//! Each module owns one command surface; shared harness pieces live in [`support`].

mod admin_auth;
mod backup;
mod bundle;
mod chat;
mod completions;
mod credentials;
mod deliverables;
mod doctor;
mod documents;
mod download;
mod error_contracts;
mod export;
mod export_streaming;
mod grammar;
mod inbox;
mod input_limits;
mod local;
mod mcp;
mod owner;
mod password_pty;
mod prompts;
mod prune;
mod pull;
mod restore;
mod roles;
mod schedules;
mod setup;
mod support;
mod tasks;
mod tasks_control;
mod tasks_read;
mod tasks_update;
mod tls;
mod usage;
mod watch;
mod webhooks;
mod workers;
