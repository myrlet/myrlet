//! Latest in-memory Worker metric snapshot: no history table, no retention, freshness from
//! the Hub acceptance stamp, and unknown distinct from zero.

use std::collections::{HashMap, HashSet};

use protocol::{
    CpuMetrics, DiskMetrics, MemoryMetrics, MetricScope, MetricsFreshness, WorkerId,
    WorkerMetricSample, WorkerMetricSampleRecord, WorkerMetricsSummary,
};
use store::metrics::MetricSnapshots;
use store::HubStore;

#[path = "common/mod.rs"]
mod common;

use common::worker::enrolled;
use common::T0;

fn sample(seq: u64, sampled_at_ms: i64) -> WorkerMetricSample {
    WorkerMetricSample {
        sample_seq: seq,
        sampled_at_ms,
        interval_ms: 10_000,
        scope: MetricScope::Container,
        cpu: CpuMetrics {
            usage_cores: Some(1.25),
            capacity_cores: Some(2.0),
        },
        memory: MemoryMetrics {
            used_bytes: Some(0),
            capacity_bytes: Some(4_294_967_296),
        },
        disk: DiskMetrics {
            total_bytes: Some(107_374_182_400),
            available_bytes: Some(53_687_091_200),
            read_bytes_per_second: None,
            write_bytes_per_second: Some(204_800.0),
        },
    }
}

#[test]
fn latest_sample_wins_by_sequence_and_freshness_is_hub_derived() {
    let snapshots = MetricSnapshots::default();
    let worker = WorkerId::new("0000000000000000").unwrap();
    assert_eq!(
        MetricsFreshness::derive(None, T0),
        MetricsFreshness::NeverReported
    );
    snapshots.record(worker.clone(), sample(10, T0), T0);
    // A delayed older sample never moves the snapshot backwards.
    snapshots.record(worker.clone(), sample(5, T0 - 1000), T0 + 1);
    let latest = snapshots.latest(&worker).expect("latest sample");
    assert_eq!(latest.sample.sample_seq, 10);
    assert_eq!(latest.accepted_at_ms, T0);
    assert_eq!(
        WorkerMetricsSummary::new(Some(latest), T0 + 30_000).freshness,
        MetricsFreshness::Fresh
    );
    // A newer sequence replaces it.
    snapshots.record(worker.clone(), sample(11, T0 + 20_000), T0 + 20_000);
    let latest = snapshots.latest(&worker).expect("latest sample");
    assert_eq!(latest.sample.sample_seq, 11);
    assert_eq!(latest.observed_zero_and_unknown(), (true, true));
    // Connection loss forgets the snapshot until the next heartbeat.
    snapshots.forget(&worker);
    assert!(snapshots.latest(&worker).is_none());
}

trait SampleAssert {
    fn observed_zero_and_unknown(&self) -> (bool, bool);
}

impl SampleAssert for WorkerMetricSampleRecord {
    fn observed_zero_and_unknown(&self) -> (bool, bool) {
        (
            self.sample.memory.used_bytes == Some(0),
            self.sample.disk.read_bytes_per_second.is_none(),
        )
    }
}

#[tokio::test]
async fn worker_projection_uses_the_in_memory_snapshot_and_loses_it_on_restart() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _) = enrolled(&store).await;
    store.approve_worker(worker.clone(), T0).await.unwrap();
    let snapshots = MetricSnapshots::default();
    snapshots.record(worker.clone(), sample(1, T0), T0);
    let listed = store
        .list_workers(HashSet::new(), snapshots.all())
        .await
        .unwrap();
    let entry = listed.iter().find(|row| row.worker_id == worker).unwrap();
    assert_eq!(entry.metrics.latest.as_ref().unwrap().sample.sample_seq, 1);
    assert_eq!(
        WorkerMetricsSummary::new(
            HashMap::<WorkerId, WorkerMetricSampleRecord>::new()
                .get(&worker)
                .cloned(),
            T0,
        )
        .freshness,
        MetricsFreshness::NeverReported,
        "a Hub restart shows metrics unavailable until the next heartbeat"
    );
}
