//! Worker fleet and read-only Hub operations stats wire DTOs.

use serde::{Deserialize, Serialize};

use crate::snapshot::SnapshotWorker;

/// `GET /v1/workers` response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerListResponse {
    pub workers: Vec<SnapshotWorker>,
}

/// `GET /v1/stats` response: a read-only Hub operations overview.
///
/// Every field is computed from existing Task and Worker rows plus the live-connection
/// map; it holds no counter state and never drifts from the authoritative store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsResponse {
    pub generated_at_ms: i64,
    pub workers: WorkerStats,
    pub tasks: TaskStatusCounts,
    pub totals: StatsTotals,
    pub queued: QueuedStats,
}

/// Worker connectivity and approval counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerStats {
    pub online: u64,
    pub offline: u64,
    pub pending_approval: u64,
}

/// Task counts per stored execution status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskStatusCounts {
    pub draft: u64,
    pub held: u64,
    pub queued: u64,
    pub starting: u64,
    pub running: u64,
    pub idle: u64,
    pub closing: u64,
    pub finished: u64,
    pub failed: u64,
    pub cancelled: u64,
}

/// Whole-store totals.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsTotals {
    pub tasks: u64,
}

/// The `queued` backlog, as an observation rather than a scheduling promise.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedStats {
    pub count: u64,
    /// Age of the oldest `queued` Task; `null` when none is queued.
    pub oldest_queued_for_ms: Option<u64>,
    /// Queued Tasks whose declared dependency conditions are all satisfied — a
    /// dependency-condition count, not a claimability verdict. It deliberately ignores
    /// Worker connectivity, approval, Slots, and capability fit; that scheduling logic
    /// stays in the scheduler.
    pub dependency_ready: u64,
}
