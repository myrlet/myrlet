//! Append-only Worker resource metric history.
//!
//! Every accepted sample is its own row keyed by `(worker_id, sample_seq)`. An identical
//! retry is an idempotent duplicate; reusing a sequence with different content is rejected
//! for that sequence while the rest of the bounded batch commits. The latest projection is
//! `MAX(sample_seq)`, never the last arrival, so a late sample cannot move it backwards.

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension, Row};

use myrlet_protocol::{
    CpuMetrics, DiskMetrics, HubEventEnvelope, MemoryMetrics, MetricScope, WorkerId,
    WorkerMetricSample, WorkerMetricSampleRecord, WorkerMetricsHistoryResponse,
    WorkerMetricsReportReceipt, WorkerMetricsReportRequest, WorkerMetricsSummary,
};

use crate::error::StoreError;
use crate::events::insert_event;
use crate::workers::load_worker;

/// Event kind for a batch that inserted at least one new sample.
pub const EVENT_WORKER_METRICS_REPORTED: &str = "worker.metrics_reported";

const SAMPLE_COLUMNS: &str = "sample_seq, sampled_at_ms, interval_ms, scope, \
     cpu_usage_cores, cpu_capacity_cores, memory_used_bytes, memory_capacity_bytes, \
     disk_total_bytes, disk_available_bytes, disk_read_bytes_per_second, \
     disk_write_bytes_per_second, accepted_at_ms";

const COLUMNS: &str = "worker_id, sample_seq, sampled_at_ms, interval_ms, scope, \
     cpu_usage_cores, cpu_capacity_cores, memory_used_bytes, memory_capacity_bytes, \
     disk_total_bytes, disk_available_bytes, disk_read_bytes_per_second, \
     disk_write_bytes_per_second, accepted_at_ms";

/// The values of one stored sample, without its Worker identity.
type RawSample = (
    i64,
    i64,
    i64,
    String,
    Option<f64>,
    Option<f64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<f64>,
    Option<f64>,
    i64,
);

fn map_values(row: &Row<'_>, offset: usize) -> rusqlite::Result<RawSample> {
    Ok((
        row.get(offset)?,
        row.get(offset + 1)?,
        row.get(offset + 2)?,
        row.get(offset + 3)?,
        row.get(offset + 4)?,
        row.get(offset + 5)?,
        row.get(offset + 6)?,
        row.get(offset + 7)?,
        row.get(offset + 8)?,
        row.get(offset + 9)?,
        row.get(offset + 10)?,
        row.get(offset + 11)?,
        row.get(offset + 12)?,
    ))
}

fn map_sample(row: &Row<'_>) -> rusqlite::Result<RawSample> {
    map_values(row, 1)
}

fn parse_scope(raw: &str) -> Result<MetricScope, StoreError> {
    MetricScope::parse(raw)
        .ok_or_else(|| StoreError::corrupt(format!("unknown stored metric scope {raw:?}")))
}

fn u64_column(value: i64, field: &str) -> Result<u64, StoreError> {
    u64::try_from(value)
        .map_err(|_| StoreError::corrupt(format!("stored metric {field} is negative")))
}

fn optional_u64(value: Option<i64>, field: &str) -> Result<Option<u64>, StoreError> {
    value.map(|value| u64_column(value, field)).transpose()
}

fn to_record(raw: RawSample) -> Result<WorkerMetricSampleRecord, StoreError> {
    let sample = WorkerMetricSample {
        sample_seq: u64_column(raw.0, "sampleSeq")?,
        sampled_at_ms: raw.1,
        interval_ms: u64_column(raw.2, "intervalMs")?,
        scope: parse_scope(&raw.3)?,
        cpu: CpuMetrics {
            usage_cores: raw.4,
            capacity_cores: raw.5,
        },
        memory: MemoryMetrics {
            used_bytes: optional_u64(raw.6, "memory.usedBytes")?,
            capacity_bytes: optional_u64(raw.7, "memory.capacityBytes")?,
        },
        disk: DiskMetrics {
            total_bytes: optional_u64(raw.8, "disk.totalBytes")?,
            available_bytes: optional_u64(raw.9, "disk.availableBytes")?,
            read_bytes_per_second: raw.10,
            write_bytes_per_second: raw.11,
        },
    };
    // A stored row was validated before insert; revalidating here keeps a hand-edited or
    // corrupt database from projecting a non-finite measurement into a read model.
    sample
        .validate()
        .map_err(|error| StoreError::corrupt(error.to_string()))?;
    Ok(WorkerMetricSampleRecord {
        sample,
        accepted_at_ms: raw.12,
    })
}

fn read_one(
    conn: &Connection,
    where_clause: &str,
    params: impl rusqlite::Params,
) -> Result<Option<WorkerMetricSampleRecord>, StoreError> {
    let sql = format!("SELECT {COLUMNS} FROM worker_metric_samples {where_clause}");
    let raw = conn
        .query_row(&sql, params, map_sample)
        .optional()?
        .map(to_record)
        .transpose()?;
    Ok(raw)
}

fn load_sample(
    conn: &Connection,
    worker_id: &WorkerId,
    sample_seq: u64,
) -> Result<Option<WorkerMetricSampleRecord>, StoreError> {
    let sample_seq = i64::try_from(sample_seq)
        .map_err(|_| StoreError::invalid("sampleSeq exceeds the stored integer range"))?;
    read_one(
        conn,
        "WHERE worker_id = ?1 AND sample_seq = ?2",
        params![worker_id.as_str(), sample_seq],
    )
}

fn fit(value: u64, field: &str) -> Result<i64, StoreError> {
    i64::try_from(value)
        .map_err(|_| StoreError::invalid(format!("{field} exceeds the stored integer range")))
}

fn optional_fit(value: Option<u64>, field: &str) -> Result<Option<i64>, StoreError> {
    value.map(|value| fit(value, field)).transpose()
}

fn insert_sample(
    conn: &Connection,
    worker_id: &WorkerId,
    sample: &WorkerMetricSample,
    accepted_at_ms: i64,
) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO worker_metric_samples (
             worker_id, sample_seq, sampled_at_ms, interval_ms, scope,
             cpu_usage_cores, cpu_capacity_cores, memory_used_bytes, memory_capacity_bytes,
             disk_total_bytes, disk_available_bytes, disk_read_bytes_per_second,
             disk_write_bytes_per_second, accepted_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            worker_id.as_str(),
            fit(sample.sample_seq, "sampleSeq")?,
            sample.sampled_at_ms,
            fit(sample.interval_ms, "intervalMs")?,
            sample.scope.as_str(),
            sample.cpu.usage_cores,
            sample.cpu.capacity_cores,
            optional_fit(sample.memory.used_bytes, "memory.usedBytes")?,
            optional_fit(sample.memory.capacity_bytes, "memory.capacityBytes")?,
            optional_fit(sample.disk.total_bytes, "disk.totalBytes")?,
            optional_fit(sample.disk.available_bytes, "disk.availableBytes")?,
            sample.disk.read_bytes_per_second,
            sample.disk.write_bytes_per_second,
            accepted_at_ms,
        ],
    )?;
    Ok(())
}

/// Append one bounded batch, deduplicating identical retries and rejecting conflicting ones.
///
/// The whole batch commits in one transaction. `conflicts` names each rejected sequence; it
/// never prevents the remaining samples from being stored. A committed batch that inserted
/// at least one row emits one `worker.metrics_reported` invalidation event, never a per-sample
/// Snapshot fanout.
pub fn record_samples(
    conn: &mut Connection,
    worker_id: &WorkerId,
    request: &WorkerMetricsReportRequest,
    now_ms: i64,
) -> Result<(WorkerMetricsReportReceipt, Option<HubEventEnvelope>), StoreError> {
    request
        .validate()
        .map_err(|source| StoreError::invalid(source.to_string()))?;
    let tx = conn.transaction()?;
    let worker = load_worker(&tx, worker_id)?;
    if worker.revoked {
        return Err(StoreError::Unauthorized);
    }

    let mut accepted = 0u64;
    let mut duplicates = 0u64;
    let mut conflicts = Vec::new();
    for sample in &request.samples {
        match load_sample(&tx, worker_id, sample.sample_seq)? {
            Some(existing) if existing.sample == *sample => duplicates += 1,
            Some(_) => conflicts.push(sample.sample_seq),
            None => {
                insert_sample(&tx, worker_id, sample, now_ms)?;
                accepted += 1;
            }
        }
    }

    let latest_sample_seq: Option<i64> = tx.query_row(
        "SELECT MAX(sample_seq) FROM worker_metric_samples WHERE worker_id = ?1",
        params![worker_id.as_str()],
        |row| row.get(0),
    )?;
    let event = if accepted > 0 {
        Some(insert_event(
            &tx,
            EVENT_WORKER_METRICS_REPORTED,
            &serde_json::json!({
                "workerId": worker_id.as_str(),
                "sampleSeq": latest_sample_seq,
                "accepted": accepted,
            }),
            now_ms,
        )?)
    } else {
        None
    };
    tx.commit()?;

    Ok((
        WorkerMetricsReportReceipt {
            accepted,
            duplicates,
            conflicts,
            latest_sample_seq: latest_sample_seq.and_then(|value| u64::try_from(value).ok()),
        },
        event,
    ))
}

/// The single latest accepted sample for one Worker, by highest `sample_seq`.
pub fn latest_sample(
    conn: &Connection,
    worker_id: &WorkerId,
) -> Result<Option<WorkerMetricSampleRecord>, StoreError> {
    read_one(
        conn,
        "WHERE worker_id = ?1 ORDER BY sample_seq DESC LIMIT 1",
        params![worker_id.as_str()],
    )
}

/// The latest accepted sample for every Worker that has ever reported, loaded once for a
/// whole Snapshot so the projection costs one query rather than one per Worker.
pub fn latest_samples(
    conn: &Connection,
) -> Result<HashMap<WorkerId, WorkerMetricSampleRecord>, StoreError> {
    let sql = format!(
        "SELECT sample.worker_id, {SAMPLE_COLUMNS} FROM worker_metric_samples AS sample \
         JOIN (SELECT worker_id AS latest_worker_id, MAX(sample_seq) AS latest_seq \
               FROM worker_metric_samples GROUP BY worker_id) AS latest \
           ON sample.worker_id = latest.latest_worker_id \
          AND sample.sample_seq = latest.latest_seq"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, map_sample(row)?)))?;
    let mut latest = HashMap::new();
    for row in rows {
        let (worker_id, raw) = row?;
        latest.insert(WorkerId::new(worker_id), to_record(raw)?);
    }
    Ok(latest)
}

/// Bounded page of one Worker's raw history over a requested observation-time range.
///
/// Rows are ordered by `sample_seq`, not `sampled_at_ms`, so an out-of-order or clock-shifted
/// sample keeps a stable position. `next_after_seq` continues strictly after this page.
pub fn history(
    conn: &Connection,
    worker_id: &WorkerId,
    from_ms: i64,
    to_ms: i64,
    after_seq: Option<u64>,
    limit: usize,
) -> Result<WorkerMetricsHistoryResponse, StoreError> {
    load_worker(conn, worker_id)?;
    let after_seq = after_seq
        .map(|value| {
            i64::try_from(value)
                .map_err(|_| StoreError::invalid("afterSeq exceeds the stored integer range"))
        })
        .transpose()?;
    let capacity = limit.saturating_add(1);
    let sql = format!(
        "SELECT {COLUMNS} FROM worker_metric_samples \
         WHERE worker_id = ?1 AND sampled_at_ms >= ?2 AND sampled_at_ms <= ?3 \
           AND (?4 IS NULL OR sample_seq > ?4) \
         ORDER BY sample_seq ASC LIMIT ?5"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(
        params![
            worker_id.as_str(),
            from_ms,
            to_ms,
            after_seq,
            i64::try_from(capacity).unwrap_or(i64::MAX)
        ],
        map_sample,
    )?;
    let mut samples = Vec::with_capacity(limit.min(256));
    let mut next_after_seq = None;
    for row in rows {
        if samples.len() == limit {
            next_after_seq = samples
                .last()
                .map(|record: &WorkerMetricSampleRecord| record.sample.sample_seq);
            break;
        }
        samples.push(to_record(row?)?);
    }
    Ok(WorkerMetricsHistoryResponse {
        worker_id: worker_id.clone(),
        from_ms,
        to_ms,
        samples,
        next_after_seq,
    })
}

/// Delete raw samples accepted before the retention boundary. Returns the deleted row count.
pub fn prune_samples(
    conn: &Connection,
    now_ms: i64,
    retention_ms: i64,
) -> Result<usize, StoreError> {
    let cutoff = now_ms.saturating_sub(retention_ms);
    let deleted = conn.execute(
        "DELETE FROM worker_metric_samples WHERE accepted_at_ms < ?1",
        params![cutoff],
    )?;
    Ok(deleted)
}

/// The Snapshot projection for one Worker: latest sample and derived freshness.
pub fn summary(
    conn: &Connection,
    worker_id: &WorkerId,
    now_ms: i64,
) -> Result<WorkerMetricsSummary, StoreError> {
    Ok(WorkerMetricsSummary::new(
        latest_sample(conn, worker_id)?,
        now_ms,
    ))
}
