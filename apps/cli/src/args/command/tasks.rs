//! Task lifecycle and read command models (`submit` through `close`).

use std::collections::BTreeMap;

/// Task management operations (`submit` … `eligibility`).
pub enum TasksCommand {
    Tree {
        id: String,
        direction: Option<protocol::TaskTreeDirection>,
        max_depth: Option<u8>,
        limit: Option<usize>,
    },
    Activity {
        id: String,
        after: Option<u64>,
        limit: Option<usize>,
    },
    /// Ascending page of durable Round summaries.
    Rounds {
        id: String,
        after: Option<u32>,
        limit: Option<u32>,
    },
    Eligibility {
        id: String,
    },
    Submit {
        file: Option<String>,
        idempotency_key: Option<String>,
        definition: Option<Box<protocol::TaskDefinition>>,
        role: Option<protocol::RoleName>,
        handle: Option<protocol::TaskHandle>,
        priority: Option<protocol::TaskPriority>,
    },
    /// Manually release an existing draft Task.
    Trigger {
        id: String,
        idempotency_key: Option<String>,
    },
    Retry {
        id: String,
        idempotency_key: Option<String>,
    },
    Import {
        file: String,
        variables: BTreeMap<String, String>,
        dry_run: bool,
        idempotency_key: Option<String>,
    },
    Cancel {
        id: String,
        idempotency_key: Option<String>,
        reason: Option<String>,
    },
    Take {
        id: String,
        idempotency_key: Option<String>,
    },
    /// Live append of one message to an idle or running Task.
    Append {
        id: String,
        request: protocol::TaskControlRequest,
        /// Correlate the accepted input with the Round it affects.
        wait: bool,
        /// Bound the `--wait` correlation in seconds.
        timeout_seconds: Option<u64>,
    },
    /// Session-preserving Interrupt of a live Task.
    Pause {
        id: String,
        request: protocol::TaskControlRequest,
    },
    /// Graceful close of a live Task.
    Close {
        id: String,
        request: protocol::TaskControlRequest,
    },
}
