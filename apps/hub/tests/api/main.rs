//! In-process Hub API tests over an in-memory store and a real loopback listener.
//!
//! Store tests own state semantics; these cases assert the HTTP status, WSS frame, or
//! camelCase wire shape each Hub route adds on top. Shared fixtures live in [`common`].

mod admin_auth;
mod archive;
mod auth;
mod capabilities;
mod chat;
#[path = "../common/mod.rs"]
mod common;
mod concurrency;
mod context;
mod control;
mod deliverable;
mod dispatch;
mod documents;
mod drafts;
mod errors;
mod events;
mod idempotency_scope;
mod identity;
mod inbox;
mod mcp;
mod metrics;
mod prometheus;
mod pull_worker;
mod reads;
mod recovery;
mod reports;
mod roles;
mod rounds;
mod scoped_credentials;
mod sessions;
mod snapshot;
mod spaces;
mod trust;
mod ui;
mod usage_stats;
mod ws_admission;
