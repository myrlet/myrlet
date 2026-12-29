//! Built-in stdio MCP server (`myrlet mcp`): newline-delimited JSON-RPC 2.0.
//!
//! `stdout` carries only MCP protocol frames; diagnostics go to `stderr`. Tool calls run
//! concurrently with stdin processing, so `ping`, other requests, and `notifications/cancelled`
//! stay responsive while a long wait such as `myrlet_watch_attention` is active. Tool calls
//! reuse the shared `client` crate and the CLI's credential selection and Hub authorization,
//! so this server adds no route, principal, or permission of its own.

mod config;
mod events;
mod io;
mod protocol;
mod server;
mod tools;

pub(super) use config::config;
pub(super) use server::serve;
