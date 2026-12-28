//! Attention watch, stats, Worker, and Role observation MCP tools.

mod brief;
mod catalog;
mod scan;
mod watch;

pub(in crate::mcp::tools) use brief::owner_brief;
pub(in crate::mcp::tools) use catalog::{list_roles, list_workers, stats};
pub(in crate::mcp::tools) use watch::watch_attention;
