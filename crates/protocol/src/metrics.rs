//! Worker resource metric samples: the Worker-to-Hub sample envelope, the stored read
//! record, the Snapshot freshness projection, and the fixed cadence/retention bounds
//! (`worker-protocol.md#worker-resource-metrics`).
//!
//! A sample is one independent historical observation, never a replaceable latest value.
//! Every measurement is optional: an unknown, unsupported, unbounded, or un-attributable
//! value is `None` (wire `null`), while an observed zero stays `Some(0.0)` / `Some(0)`.

use serde::{Deserialize, Serialize};

use crate::id::WorkerId;

/// Configured sampling cadence: one sample every 10 seconds.
pub const METRIC_SAMPLE_CADENCE_MS: u64 = 10_000;
/// Freshness budget measured from the Hub acceptance stamp.
pub const METRIC_FRESHNESS_MS: i64 = 30_000;
/// Full-resolution raw-history retention: 30 days.
pub const METRIC_RAW_RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1_000;
/// Maximum samples the Worker may include in one report request, and the Hub accepts.
pub const MAX_METRIC_BATCH_SAMPLES: usize = 240;
/// Default and maximum page sizes for a bounded history read.
pub const DEFAULT_METRIC_HISTORY_LIMIT: usize = 200;
pub const MAX_METRIC_HISTORY_LIMIT: usize = 1_000;
/// Maximum time span one history query may cover.
pub const MAX_METRIC_HISTORY_RANGE_MS: i64 = METRIC_RAW_RETENTION_MS;
/// Default history window when the caller omits `fromMs`: one hour.
pub const DEFAULT_METRIC_HISTORY_RANGE_MS: i64 = 60 * 60 * 1_000;
/// Maximum accepted `intervalMs`; a longer measurement window is not a credible sample.
pub const MAX_METRIC_INTERVAL_MS: u64 = 60 * 60 * 1_000;

/// The execution boundary the measurements describe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricScope {
    /// A container or cgroup boundary.
    Container,
    /// A virtual machine.
    Vm,
    /// The host itself.
    Host,
}

impl MetricScope {
    /// Canonical wire token.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Container => "container",
            Self::Vm => "vm",
            Self::Host => "host",
        }
    }

    /// Parse the canonical wire token; anything else is refused.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "container" => Some(Self::Container),
            "vm" => Some(Self::Vm),
            "host" => Some(Self::Host),
            _ => None,
        }
    }
}

/// CPU observations in cores, never a precomputed percentage.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CpuMetrics {
    /// CPU consumed over `intervalMs`, in cores.
    #[serde(default)]
    pub usage_cores: Option<f64>,
    /// Effective CPU capacity of this boundary, when known.
    #[serde(default)]
    pub capacity_cores: Option<f64>,
}

/// Current memory usage and effective capacity at the execution boundary.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryMetrics {
    #[serde(default)]
    pub used_bytes: Option<u64>,
    #[serde(default)]
    pub capacity_bytes: Option<u64>,
}

/// Disk capacity of the filesystem containing `MYRLET_HOME`, plus attributable I/O rates.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiskMetrics {
    #[serde(default)]
    pub total_bytes: Option<u64>,
    #[serde(default)]
    pub available_bytes: Option<u64>,
    #[serde(default)]
    pub read_bytes_per_second: Option<f64>,
    #[serde(default)]
    pub write_bytes_per_second: Option<f64>,
}

/// One Worker resource observation (`worker-protocol.md#worker-resource-metrics`).
///
/// `sampleSeq` orders samples per Worker across reconnects and restarts; `sampledAtMs` is
/// the Worker observation time and may move with the Worker wall clock. `intervalMs` is the
/// actual elapsed measurement window used for the CPU and I/O rates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerMetricSample {
    pub sample_seq: u64,
    pub sampled_at_ms: i64,
    pub interval_ms: u64,
    pub scope: MetricScope,
    pub cpu: CpuMetrics,
    pub memory: MemoryMetrics,
    pub disk: DiskMetrics,
}

impl WorkerMetricSample {
    /// Enforce the sample envelope bounds and the "negative or non-finite is not a
    /// measurement" rule. Unknown remains `None`; an observed zero validates.
    pub fn validate(&self) -> Result<(), MetricValidationError> {
        if self.sampled_at_ms < 0 {
            return Err(MetricValidationError::NegativeSampledAtMs);
        }
        if self.interval_ms == 0 || self.interval_ms > MAX_METRIC_INTERVAL_MS {
            return Err(MetricValidationError::IntervalOutOfRange {
                interval_ms: self.interval_ms,
            });
        }
        validate_ratio("cpu.usageCores", self.cpu.usage_cores)?;
        validate_ratio("cpu.capacityCores", self.cpu.capacity_cores)?;
        validate_bytes("memory.usedBytes", self.memory.used_bytes)?;
        validate_bytes("memory.capacityBytes", self.memory.capacity_bytes)?;
        validate_bytes("disk.totalBytes", self.disk.total_bytes)?;
        validate_bytes("disk.availableBytes", self.disk.available_bytes)?;
        validate_ratio("disk.readBytesPerSecond", self.disk.read_bytes_per_second)?;
        validate_ratio("disk.writeBytesPerSecond", self.disk.write_bytes_per_second)?;
        Ok(())
    }
}

/// One accepted sample with the Hub ingestion stamp the Worker never supplies.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerMetricSampleRecord {
    #[serde(flatten)]
    pub sample: WorkerMetricSample,
    /// Hub acceptance time; freshness is computed from this, not from the Worker clock.
    pub accepted_at_ms: i64,
}

/// Freshness of the latest accepted sample, independent of connection state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MetricsFreshness {
    /// The newest sample was accepted within the freshness budget.
    Fresh,
    /// A sample exists but its acceptance is older than the freshness budget.
    Stale,
    /// The Worker has never reported a sample.
    #[default]
    NeverReported,
}

impl MetricsFreshness {
    /// Derive freshness from the latest Hub acceptance stamp.
    pub fn derive(latest_accepted_at_ms: Option<i64>, now_ms: i64) -> Self {
        match latest_accepted_at_ms {
            None => Self::NeverReported,
            Some(accepted_at_ms)
                if now_ms.saturating_sub(accepted_at_ms) <= METRIC_FRESHNESS_MS =>
            {
                Self::Fresh
            }
            Some(_) => Self::Stale,
        }
    }
}

/// The latest sample projection carried by the Global Snapshot and Worker Detail.
///
/// It never embeds raw history; callers that need trends read the bounded history route.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerMetricsSummary {
    #[serde(default)]
    pub latest: Option<WorkerMetricSampleRecord>,
    #[serde(default)]
    pub freshness: MetricsFreshness,
}

impl WorkerMetricsSummary {
    /// Project one latest record and its freshness.
    pub fn new(latest: Option<WorkerMetricSampleRecord>, now_ms: i64) -> Self {
        let freshness =
            MetricsFreshness::derive(latest.as_ref().map(|record| record.accepted_at_ms), now_ms);
        Self { latest, freshness }
    }
}

/// `POST /v1/worker/metrics` request: a bounded batch in ascending report order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerMetricsReportRequest {
    pub samples: Vec<WorkerMetricSample>,
}

impl WorkerMetricsReportRequest {
    /// Enforce the non-empty batch bound and every sample envelope.
    pub fn validate(&self) -> Result<(), MetricValidationError> {
        if self.samples.is_empty() {
            return Err(MetricValidationError::EmptyBatch);
        }
        if self.samples.len() > MAX_METRIC_BATCH_SAMPLES {
            return Err(MetricValidationError::BatchTooLarge {
                reported: self.samples.len(),
            });
        }
        for sample in &self.samples {
            sample.validate()?;
        }
        Ok(())
    }
}

/// `POST /v1/worker/metrics` receipt. A `conflict` sequence reused an existing sequence
/// with different content and was rejected; every other sample in the batch is durable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerMetricsReportReceipt {
    /// Newly inserted samples.
    pub accepted: u64,
    /// Identical retries already stored, counted as idempotent.
    pub duplicates: u64,
    /// Sequence numbers rejected because their stored content differs.
    #[serde(default)]
    pub conflicts: Vec<u64>,
    /// Highest accepted sample sequence for this Worker after the batch.
    pub latest_sample_seq: Option<u64>,
}

/// `GET /v1/workers/{id}/metrics/history` response: one bounded page in `sampleSeq` order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerMetricsHistoryResponse {
    pub worker_id: WorkerId,
    pub from_ms: i64,
    pub to_ms: i64,
    pub samples: Vec<WorkerMetricSampleRecord>,
    /// Continue strictly after this sequence; `null` when this page is the last.
    pub next_after_seq: Option<u64>,
}

fn validate_ratio(field: &'static str, value: Option<f64>) -> Result<(), MetricValidationError> {
    match value {
        None => Ok(()),
        Some(value) if !value.is_finite() => Err(MetricValidationError::NonFinite { field }),
        Some(value) if value < 0.0 => Err(MetricValidationError::Negative { field }),
        Some(_) => Ok(()),
    }
}

fn validate_bytes(field: &'static str, value: Option<u64>) -> Result<(), MetricValidationError> {
    match value {
        None => Ok(()),
        Some(value) if value > i64::MAX as u64 => {
            Err(MetricValidationError::ValueTooLarge { field })
        }
        Some(_) => Ok(()),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum MetricValidationError {
    #[error("a metric batch must contain at least one sample")]
    EmptyBatch,
    #[error("a metric batch reports {reported} samples, maximum is {MAX_METRIC_BATCH_SAMPLES}")]
    BatchTooLarge { reported: usize },
    #[error("sampledAtMs must be nonnegative")]
    NegativeSampledAtMs,
    #[error("intervalMs must be between 1 and {MAX_METRIC_INTERVAL_MS}, got {interval_ms}")]
    IntervalOutOfRange { interval_ms: u64 },
    #[error("{field} must be a finite number")]
    NonFinite { field: &'static str },
    #[error("{field} must be nonnegative")]
    Negative { field: &'static str },
    #[error("{field} exceeds the stored integer range")]
    ValueTooLarge { field: &'static str },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> WorkerMetricSample {
        WorkerMetricSample {
            sample_seq: 42,
            sampled_at_ms: 1_796_730_000_000,
            interval_ms: 10_000,
            scope: MetricScope::Container,
            cpu: CpuMetrics {
                usage_cores: Some(1.25),
                capacity_cores: Some(2.0),
            },
            memory: MemoryMetrics {
                used_bytes: Some(1_073_741_824),
                capacity_bytes: Some(4_294_967_296),
            },
            disk: DiskMetrics {
                total_bytes: Some(107_374_182_400),
                available_bytes: Some(53_687_091_200),
                read_bytes_per_second: Some(102_400.0),
                write_bytes_per_second: Some(204_800.0),
            },
        }
    }

    #[test]
    fn the_envelope_is_camel_case_and_round_trips() {
        let value = serde_json::to_value(sample()).unwrap();
        assert_eq!(value["sampleSeq"], 42);
        assert_eq!(value["sampledAtMs"], 1_796_730_000_000_i64);
        assert_eq!(value["intervalMs"], 10_000);
        assert_eq!(value["scope"], "container");
        assert_eq!(value["cpu"]["usageCores"], 1.25);
        assert_eq!(value["memory"]["usedBytes"], 1_073_741_824);
        assert_eq!(value["disk"]["readBytesPerSecond"], 102_400.0);
        assert_eq!(
            serde_json::from_value::<WorkerMetricSample>(value).unwrap(),
            sample()
        );
    }

    #[test]
    fn unknown_is_null_while_an_observed_zero_stays_zero() {
        let mut observed = sample();
        observed.cpu.usage_cores = Some(0.0);
        observed.memory.used_bytes = Some(0);
        observed.disk.read_bytes_per_second = Some(0.0);
        let value = serde_json::to_value(&observed).unwrap();
        assert_eq!(value["cpu"]["usageCores"], 0.0);
        assert_eq!(value["memory"]["usedBytes"], 0);
        assert_eq!(value["disk"]["readBytesPerSecond"], 0.0);

        let mut unknown = sample();
        unknown.cpu.usage_cores = None;
        unknown.memory.used_bytes = None;
        unknown.disk.read_bytes_per_second = None;
        let value = serde_json::to_value(&unknown).unwrap();
        assert!(value["cpu"]["usageCores"].is_null());
        assert!(value["memory"]["usedBytes"].is_null());
        assert!(value["disk"]["readBytesPerSecond"].is_null());
    }

    #[test]
    fn missing_optional_measurements_decode_as_null() {
        let value = json!({
            "sampleSeq": 1,
            "sampledAtMs": 0,
            "intervalMs": 1000,
            "scope": "host",
            "cpu": {},
            "memory": {},
            "disk": {}
        });
        let decoded: WorkerMetricSample = serde_json::from_value(value).unwrap();
        assert_eq!(
            decoded,
            WorkerMetricSample {
                sample_seq: 1,
                sampled_at_ms: 0,
                interval_ms: 1_000,
                scope: MetricScope::Host,
                cpu: CpuMetrics::default(),
                memory: MemoryMetrics::default(),
                disk: DiskMetrics::default(),
            }
        );
    }

    #[test]
    fn unknown_fields_and_scopes_are_rejected() {
        let mut value = serde_json::to_value(sample()).unwrap();
        value["unknownField"] = json!(1);
        assert!(serde_json::from_value::<WorkerMetricSample>(value).is_err());
        let mut value = serde_json::to_value(sample()).unwrap();
        value["scope"] = json!("process");
        assert!(serde_json::from_value::<WorkerMetricSample>(value).is_err());
    }

    #[test]
    fn validation_rejects_negative_nonfinite_and_out_of_range_values() {
        let mut invalid = sample();
        invalid.sampled_at_ms = -1;
        assert!(invalid.validate().is_err());
        let mut invalid = sample();
        invalid.interval_ms = 0;
        assert!(invalid.validate().is_err());
        let mut invalid = sample();
        invalid.interval_ms = MAX_METRIC_INTERVAL_MS + 1;
        assert!(invalid.validate().is_err());
        let mut invalid = sample();
        invalid.cpu.usage_cores = Some(f64::NAN);
        assert!(invalid.validate().is_err());
        let mut invalid = sample();
        invalid.cpu.capacity_cores = Some(f64::INFINITY);
        assert!(invalid.validate().is_err());
        let mut invalid = sample();
        invalid.disk.write_bytes_per_second = Some(-1.0);
        assert!(invalid.validate().is_err());
        let mut invalid = sample();
        invalid.memory.used_bytes = Some(u64::MAX);
        assert!(invalid.validate().is_err());
        assert!(sample().validate().is_ok());
    }

    #[test]
    fn batch_bounds_are_enforced() {
        let empty = WorkerMetricsReportRequest {
            samples: Vec::new(),
        };
        assert!(empty.validate().is_err());
        let too_many = WorkerMetricsReportRequest {
            samples: vec![sample(); MAX_METRIC_BATCH_SAMPLES + 1],
        };
        assert!(too_many.validate().is_err());
        let mut invalid = sample();
        invalid.interval_ms = 0;
        assert!(WorkerMetricsReportRequest {
            samples: vec![invalid]
        }
        .validate()
        .is_err());
    }

    #[test]
    fn freshness_is_derived_from_the_hub_acceptance_stamp() {
        assert_eq!(
            MetricsFreshness::derive(None, 100_000),
            MetricsFreshness::NeverReported
        );
        assert_eq!(
            MetricsFreshness::derive(Some(70_000), 100_000),
            MetricsFreshness::Fresh
        );
        assert_eq!(
            MetricsFreshness::derive(Some(100_000 - METRIC_FRESHNESS_MS), 100_000),
            MetricsFreshness::Fresh
        );
        assert_eq!(
            MetricsFreshness::derive(Some(100_000 - METRIC_FRESHNESS_MS - 1), 100_000),
            MetricsFreshness::Stale
        );
        // A Worker clock ahead of the Hub must not fabricate staleness.
        assert_eq!(
            MetricsFreshness::derive(Some(120_000), 100_000),
            MetricsFreshness::Fresh
        );
    }

    #[test]
    fn a_stored_record_flattens_the_sample_and_adds_accepted_at_ms() {
        let record = WorkerMetricSampleRecord {
            sample: sample(),
            accepted_at_ms: 1_796_730_000_500,
        };
        let value = serde_json::to_value(&record).unwrap();
        assert_eq!(value["sampleSeq"], 42);
        assert_eq!(value["acceptedAtMs"], 1_796_730_000_500_i64);
        assert!(value.get("sample").is_none());
        assert_eq!(
            serde_json::from_value::<WorkerMetricSampleRecord>(value).unwrap(),
            record
        );
    }

    #[test]
    fn the_summary_projects_latest_and_freshness() {
        let record = WorkerMetricSampleRecord {
            sample: sample(),
            accepted_at_ms: 90_000,
        };
        let summary = WorkerMetricsSummary::new(Some(record.clone()), 100_000);
        assert_eq!(summary.latest, Some(record));
        assert_eq!(summary.freshness, MetricsFreshness::Fresh);
        let never = WorkerMetricsSummary::new(None, 100_000);
        assert_eq!(never.freshness, MetricsFreshness::NeverReported);
        assert_eq!(never.latest, None);
    }
}
