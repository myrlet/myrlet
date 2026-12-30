//! Fixed page, match-count, and serialized-byte budgets for one attention scan.

use serde::Serialize;

/// Maximum SQLite Inbox and Space Chat pages read by one attention watch call.
pub(super) const SCAN_PAGE_BUDGET: usize = 8;
/// Maximum Inbox and Space Chat matches retained by one attention watch call.
pub(super) const SCAN_MATCH_BUDGET: usize = 64;
/// Maximum serialized Inbox and Space Chat match bytes retained by one attention watch call.
pub(super) const SCAN_BYTE_BUDGET: usize = 32 * 1024;
/// Maximum failed-Task deltas delivered by one attention scan step; one lookahead row
/// detects a remaining backlog.
pub(super) const FAILED_TASK_PAGE: usize = 64;

/// Fixed bounds applied to one attention scan invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ScanBudget {
    pub(super) pages: usize,
    pub(super) matches: usize,
    pub(super) bytes: usize,
}

impl Default for ScanBudget {
    fn default() -> Self {
        Self {
            pages: SCAN_PAGE_BUDGET,
            matches: SCAN_MATCH_BUDGET,
            bytes: SCAN_BYTE_BUDGET,
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct ScanUsage {
    pages: usize,
    matches: usize,
    bytes: usize,
}

impl ScanUsage {
    pub(super) fn page_budget_remaining(&self, budget: &ScanBudget) -> bool {
        self.pages < budget.pages
    }

    pub(super) fn match_budget_reached(&self, budget: &ScanBudget) -> bool {
        self.matches > 0 && (self.matches >= budget.matches || self.bytes >= budget.bytes)
    }

    pub(super) fn budget_reached(&self, budget: &ScanBudget) -> bool {
        !self.page_budget_remaining(budget) || self.match_budget_reached(budget)
    }

    pub(super) fn match_fits(&self, bytes: usize, budget: &ScanBudget) -> bool {
        // Always retain at least one proven match so an item larger than the byte
        // budget cannot make the continuation repeat the same position forever.
        self.matches == 0
            || (self.matches < budget.matches && self.bytes.saturating_add(bytes) <= budget.bytes)
    }

    pub(super) fn record_match(&mut self, bytes: usize) {
        self.matches = self.matches.saturating_add(1);
        self.bytes = self.bytes.saturating_add(bytes);
    }

    pub(super) fn record_page(&mut self) {
        self.pages = self.pages.saturating_add(1);
    }
}

pub(super) fn serialized_match_bytes<T: Serialize>(item: &T) -> Result<usize, String> {
    serde_json::to_vec(item)
        .map(|bytes| bytes.len().saturating_add(1))
        .map_err(|error| format!("could not measure attention scan match: {error}"))
}
