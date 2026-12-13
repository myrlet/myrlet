//! The one decision line a targeted `watch` prints.

use std::io::{self, Write};

use protocol::TaskState;
use serde::Serialize;

use super::{sanitize_terminal, to_json};

/// Whether a targeted wait ended on an observed terminal Task or on its deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchOutcome {
    Terminal,
    Timeout,
}

impl WatchOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Timeout => "timeout",
        }
    }
}

/// One Task observed terminal by an authoritative read.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchTerminal {
    pub id: String,
    #[serde(flatten)]
    pub status: TaskState,
}

/// The compact decision object a targeted `watch` emits on terminal or timeout.
///
/// `terminal` holds only statuses confirmed by an authoritative Task read; every other
/// requested ID, including one whose state could not be verified, stays in `remaining`
/// in argument order. `finished` is an observation, never a success verdict.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchDecision {
    pub outcome: WatchOutcome,
    pub terminal: Vec<WatchTerminal>,
    pub remaining: Vec<String>,
}

impl WatchDecision {
    /// A wait that observed at least one terminal target.
    pub fn terminal(terminal: Vec<WatchTerminal>, remaining: Vec<String>) -> Self {
        Self {
            outcome: WatchOutcome::Terminal,
            terminal,
            remaining,
        }
    }

    /// A wait that reached its explicit `--timeout` with outstanding targets.
    pub fn timeout(remaining: Vec<String>) -> Self {
        Self {
            outcome: WatchOutcome::Timeout,
            terminal: Vec::new(),
            remaining,
        }
    }

    pub fn timed_out(&self) -> bool {
        self.outcome == WatchOutcome::Timeout
    }
}

/// Print the targeted decision as one JSON object, or as human `label: value` lines.
pub fn watch_decision<W: Write>(
    out: &mut W,
    decision: &WatchDecision,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        return to_json(out, decision);
    }
    writeln!(out, "outcome: {}", decision.outcome.as_str())?;
    let terminal = if decision.terminal.is_empty() {
        "none".to_string()
    } else {
        decision
            .terminal
            .iter()
            .map(|seen| format!("{} {}", sanitize_terminal(&seen.id), seen.status.as_str()))
            .collect::<Vec<_>>()
            .join(", ")
    };
    writeln!(out, "terminal: {terminal}")?;
    let remaining = if decision.remaining.is_empty() {
        "none".to_string()
    } else {
        decision
            .remaining
            .iter()
            .map(|id| sanitize_terminal(id))
            .collect::<Vec<_>>()
            .join(", ")
    };
    writeln!(out, "remaining: {remaining}")
}
