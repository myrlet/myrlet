//! Compact cross-Space operational brief for Owner Agents.
//!
//! The brief is a pure projection over existing read models: the Global Snapshot
//! (Workers and bounded Task summaries), the Space catalog, Coordinator Document
//! pointers, bounded Space Chat pages, and Inbox pages. It adds no state and no storage.

mod build;
mod inbox;
mod mentions;
mod types;

#[cfg(test)]
mod tests;

pub use build::*;
pub use inbox::*;
pub use mentions::*;
pub use types::*;

/// Maximum recent `@owner`/`@admin` Space Chat messages carried by one brief.
pub const OWNER_BRIEF_RECENT_MENTION_LIMIT: usize = 20;
/// Maximum pending unanswered Inbox decisions returned by one brief.
pub const OWNER_BRIEF_PENDING_DECISION_LIMIT: usize = 20;
/// Approximate byte budget for pending unanswered Inbox decisions returned by one brief.
pub const OWNER_BRIEF_PENDING_DECISION_BYTE_LIMIT: usize = 64 * 1024;
/// Maximum Inbox pages scanned by one brief before reporting truncation.
pub const OWNER_BRIEF_INBOX_PAGE_LIMIT: usize = 10;
/// Maximum Inbox records inspected by one brief before reporting truncation.
pub const OWNER_BRIEF_INBOX_RECORD_LIMIT: usize = 500;
/// Wall-clock budget between Inbox page reads before returning a truncated brief.
pub const OWNER_BRIEF_INBOX_TIME_BUDGET_MS: u64 = 10_000;
/// Maximum distinct Spaces scanned for recent Owner mentions by one brief.
pub const OWNER_BRIEF_MENTION_SPACE_LIMIT: usize = 10;
/// Maximum Space Chat pages read for recent Owner mentions by one brief.
pub const OWNER_BRIEF_MENTION_PAGE_LIMIT: usize = 10;
/// Maximum Space Chat messages inspected for recent Owner mentions by one brief.
pub const OWNER_BRIEF_MENTION_RECORD_LIMIT: usize = 500;
/// Approximate byte budget for recent Owner mention input and retained output.
pub const OWNER_BRIEF_RECENT_MENTION_BYTE_LIMIT: usize = 64 * 1024;
/// Wall-clock budget between Space Chat page reads before returning a truncated brief.
pub const OWNER_BRIEF_MENTION_TIME_BUDGET_MS: u64 = 10_000;
