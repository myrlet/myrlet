//! End-to-end store tests over an in-memory Hub database.
//!
//! Each module owns one decision surface; shared fixtures live in [`support`].

mod activity;
mod authority;
mod capabilities;
mod claims;
mod deliverable;
mod drafts;
mod eligibility;
mod events;
mod graph;
mod lifecycle;
mod mcp_events;
mod reports;
mod result;
mod roles;
mod scheduled;
mod submission;
mod webhooks;

#[path = "../common/mod.rs"]
mod common;
mod support;
