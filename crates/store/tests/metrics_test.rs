//! Worker resource metric history: append-only retention, idempotent retries, conflicting
//! sequence rejection, latest-by-sequence projection, bounded range reads, and restart reads.

use std::collections::HashSet;

use protocol::{
    CpuMetrics, DiskMetrics, MemoryMetrics, MetricScope, MetricsFreshness, WorkerId,
    WorkerMetricSample, WorkerMetricsReportRequest,
};
use store::HubStore;

#[path = "common/mod.rs"]
mod common;

use common::worker::pair_as;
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

fn request(samples: Vec<WorkerMetricSample>) -> WorkerMetricsReportRequest {
    WorkerMetricsReportRequest { samples }
}

async fn pair(store: &HubStore) -> WorkerId {
    pair_as(store, "0000000000000000").await.0
}

#[tokio::test]
async fn identical_retries_are_idempotent_and_conflicts_are_rejected_per_sequence() {
    let store = HubStore::open_in_memory().unwrap();
    let worker = pair(&store).await;

    let first = store
        .record_metric_samples(
            worker.clone(),
            request(vec![sample(1, T0), sample(2, T0 + 10)]),
            T0,
        )
        .await
        .unwrap()
        .0;
    assert_eq!(first.accepted, 2);
    assert_eq!(first.duplicates, 0);
    assert!(first.conflicts.is_empty());
    assert_eq!(first.latest_sample_seq, Some(2));

    // An exact retry is idempotent; the new third sample still commits.
    let replay = store
        .record_metric_samples(
            worker.clone(),
            request(vec![sample(1, T0), sample(2, T0 + 10), sample(3, T0 + 20)]),
            T0 + 30,
        )
        .await
        .unwrap()
        .0;
    assert_eq!(replay.accepted, 1);
    assert_eq!(replay.duplicates, 2);
    assert!(replay.conflicts.is_empty());
    assert_eq!(replay.latest_sample_seq, Some(3));

    // Reusing a sequence with different content rejects exactly that sample.
    let mut conflicting = sample(2, T0 + 10);
    conflicting.cpu.usage_cores = Some(9.0);
    let rejected = store
        .record_metric_samples(
            worker.clone(),
            request(vec![sample(4, T0 + 40), conflicting]),
            T0 + 50,
        )
        .await
        .unwrap()
        .0;
    assert_eq!(rejected.accepted, 1);
    assert_eq!(rejected.duplicates, 0);
    assert_eq!(rejected.conflicts, vec![2]);

    let history = store
        .worker_metric_history(worker, T0, T0 + 60, None, 100)
        .await
        .unwrap();
    assert_eq!(
        history
            .samples
            .iter()
            .map(|record| record.sample.sample_seq)
            .collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    // The conflicting content was never stored.
    assert_eq!(history.samples[1].sample.cpu.usage_cores, Some(1.25));
}

#[tokio::test]
async fn the_latest_projection_follows_the_highest_sequence_not_arrival_or_wall_clock() {
    let store = HubStore::open_in_memory().unwrap();
    let worker = pair(&store).await;

    store
        .record_metric_samples(worker.clone(), request(vec![sample(10, T0)]), T0)
        .await
        .unwrap();
    // A previously unseen earlier sample is retained but does not move latest backwards.
    store
        .record_metric_samples(worker.clone(), request(vec![sample(5, T0 + 5_000)]), T0 + 1)
        .await
        .unwrap();
    // A higher sequence with an older wall clock still wins: ordering is by sequence.
    store
        .record_metric_samples(
            worker.clone(),
            request(vec![sample(11, T0 - 5_000)]),
            T0 + 2,
        )
        .await
        .unwrap();

    let history = store
        .worker_metric_history(worker.clone(), T0 - 10_000, T0 + 10_000, None, 100)
        .await
        .unwrap();
    assert_eq!(
        history
            .samples
            .iter()
            .map(|record| record.sample.sample_seq)
            .collect::<Vec<_>>(),
        vec![5, 10, 11],
        "history is ordered by sampleSeq"
    );

    let workers = store.list_workers(HashSet::new()).await.unwrap();
    let projected = workers
        .iter()
        .find(|candidate| candidate.worker_id == worker)
        .expect("the Worker is projected");
    let latest = projected
        .metrics
        .latest
        .as_ref()
        .expect("the latest sample is projected");
    assert_eq!(latest.sample.sample_seq, 11);
    assert_eq!(latest.sample.sampled_at_ms, T0 - 5_000);
}

#[tokio::test]
async fn history_reads_are_bounded_paginated_and_worker_scoped() {
    let store = HubStore::open_in_memory().unwrap();
    let worker_a = pair(&store).await;
    let worker_b = pair_as(&store, "1111111111110000").await.0;

    store
        .record_metric_samples(
            worker_a.clone(),
            request(vec![
                sample(1, T0),
                sample(2, T0 + 10),
                sample(3, T0 + 20),
                sample(4, T0 + 30),
            ]),
            T0,
        )
        .await
        .unwrap();
    store
        .record_metric_samples(worker_b.clone(), request(vec![sample(1, T0)]), T0)
        .await
        .unwrap();

    let first = store
        .worker_metric_history(worker_a.clone(), T0, T0 + 30, None, 2)
        .await
        .unwrap();
    assert_eq!(first.samples.len(), 2);
    assert_eq!(first.next_after_seq, Some(2));

    let second = store
        .worker_metric_history(worker_a.clone(), T0, T0 + 30, first.next_after_seq, 2)
        .await
        .unwrap();
    assert_eq!(
        second
            .samples
            .iter()
            .map(|record| record.sample.sample_seq)
            .collect::<Vec<_>>(),
        vec![3, 4]
    );
    assert_eq!(second.next_after_seq, None);

    // The observation-time range filters samples; pagination is still by sequence.
    let time_range = store
        .worker_metric_history(worker_a.clone(), T0 + 15, T0 + 25, None, 100)
        .await
        .unwrap();
    assert_eq!(
        time_range
            .samples
            .iter()
            .map(|record| record.sample.sample_seq)
            .collect::<Vec<_>>(),
        vec![3]
    );

    // One Worker's read never includes another's sample.
    let other = store
        .worker_metric_history(worker_b, T0, T0 + 30, None, 100)
        .await
        .unwrap();
    assert_eq!(other.samples.len(), 1);
}

#[tokio::test]
async fn a_restart_serves_persisted_history_and_the_latest_projection() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hub").join("hub.sqlite");
    let worker;
    {
        let store = HubStore::open(&path).unwrap();
        worker = pair(&store).await;
        store
            .record_metric_samples(
                worker.clone(),
                request(vec![sample(1, T0), sample(2, T0 + 10)]),
                T0,
            )
            .await
            .unwrap();
    }

    let reopened = HubStore::open(&path).unwrap();
    let history = reopened
        .worker_metric_history(worker.clone(), T0, T0 + 10, None, 100)
        .await
        .unwrap();
    assert_eq!(history.samples.len(), 2);
    let workers = reopened.list_workers(HashSet::new()).await.unwrap();
    let projected = workers
        .iter()
        .find(|candidate| candidate.worker_id == worker)
        .expect("the Worker is projected");
    assert_eq!(
        projected.metrics.latest.as_ref().unwrap().sample.sample_seq,
        2
    );
    assert_eq!(
        projected.metrics.latest.as_ref().unwrap().accepted_at_ms,
        T0,
        "the original Hub acceptance stamp survives restart"
    );
}

#[tokio::test]
async fn freshness_is_fresh_stale_or_never_reported_by_acceptance_time() {
    let store = HubStore::open_in_memory().unwrap();
    let worker = pair(&store).await;

    let before = store.list_workers(HashSet::new()).await.unwrap();
    let never = before
        .iter()
        .find(|candidate| candidate.worker_id == worker)
        .unwrap();
    assert_eq!(never.metrics.freshness, MetricsFreshness::NeverReported);
    assert!(never.metrics.latest.is_none());

    // An accepted sample whose acceptance stamp is far in the past is stale.
    store
        .record_metric_samples(worker.clone(), request(vec![sample(1, T0)]), T0)
        .await
        .unwrap();
    let stale = store.list_workers(HashSet::new()).await.unwrap();
    let stale = stale
        .iter()
        .find(|candidate| candidate.worker_id == worker)
        .unwrap();
    assert_eq!(stale.metrics.freshness, MetricsFreshness::Stale);
    let detail = store
        .worker_detail(
            worker.clone(),
            HashSet::new(),
            store::access::WorkerView::Admin,
            0,
        )
        .await
        .unwrap();
    assert!(detail.worker.metrics.latest.is_some());
    assert_eq!(detail.worker.metrics.freshness, MetricsFreshness::Stale);

    // A newly accepted sample inside the 30 second budget is fresh, independently of the
    // Worker's connection state (the Worker is offline in this test).
    store
        .record_metric_samples(
            worker.clone(),
            request(vec![sample(2, T0 + 10)]),
            protocol::now_ms(),
        )
        .await
        .unwrap();
    let fresh = store.list_workers(HashSet::new()).await.unwrap();
    let fresh = fresh
        .iter()
        .find(|candidate| candidate.worker_id == worker)
        .unwrap();
    assert_eq!(fresh.metrics.freshness, MetricsFreshness::Fresh);
    assert!(!fresh.online, "freshness is independent of connectivity");
}

#[tokio::test]
async fn retention_removes_only_samples_older_than_thirty_days() {
    let store = HubStore::open_in_memory().unwrap();
    let worker = pair(&store).await;
    store
        .record_metric_samples(
            worker.clone(),
            request(vec![sample(1, T0), sample(2, T0 + 10)]),
            T0,
        )
        .await
        .unwrap();
    let later = T0 + 40 * 24 * 60 * 60 * 1_000;
    store
        .record_metric_samples(worker.clone(), request(vec![sample(3, later)]), later)
        .await
        .unwrap();

    // One millisecond before thirty days, both original samples remain.
    let sweep = store
        .prune_retained(
            0,
            0,
            std::path::PathBuf::from("/tmp"),
            0,
            T0 + protocol::METRIC_RAW_RETENTION_MS - 1,
        )
        .await
        .unwrap();
    assert_eq!(sweep.metric_samples, 0);
    let history = store
        .worker_metric_history(worker.clone(), T0 - 1, later + 1, None, 100)
        .await
        .unwrap();
    assert_eq!(history.samples.len(), 3);

    // Past thirty days the two old samples are swept; the recent one remains.
    let sweep = store
        .prune_retained(
            0,
            0,
            std::path::PathBuf::from("/tmp"),
            0,
            T0 + protocol::METRIC_RAW_RETENTION_MS + 1,
        )
        .await
        .unwrap();
    assert_eq!(sweep.metric_samples, 2);
    let history = store
        .worker_metric_history(worker.clone(), T0 - 1, later + 1, None, 100)
        .await
        .unwrap();
    assert_eq!(
        history
            .samples
            .iter()
            .map(|record| record.sample.sample_seq)
            .collect::<Vec<_>>(),
        vec![3],
        "no downsampling: the remaining raw sample is independently queryable"
    );
}
