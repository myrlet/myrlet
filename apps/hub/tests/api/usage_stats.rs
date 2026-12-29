#![allow(unused_imports)]

//! Usage and latency aggregation over HTTP: cohort filters, token totals, Round duration
//! percentiles, per-Worker breakdown, validation, and read authorization.

use std::sync::Arc;

use crate::common::*;

use protocol::{
    CancelTaskRequest, ClaimTaskRequest, LifecycleEvent, LifecycleReport, RoundEndReason,
    RoundResultReport, SpaceAccessLevel, SpaceId, TaskDefinition, TaskId, Usage, WorkerId,
    WorkerInventory,
};
use store::access::Coordinator;
use store::HubStore;

const T0: i64 = 1_764_070_000_000;
const WORKER_A: &str = "000000000000000A";
const WORKER_B: &str = "1111111111111111";

async fn submit_definition_at(
    hub: &Hub,
    key: &str,
    definition: TaskDefinition,
    created_at_ms: i64,
) -> TaskId {
    hub.store()
        .create_task(
            key.to_string(),
            definition,
            Coordinator::admin(),
            created_at_ms,
        )
        .await
        .unwrap()
        .0
        .id
}

async fn submit_at(hub: &Hub, key: &str, space: &str, created_at_ms: i64) -> TaskId {
    let definition: TaskDefinition = serde_json::from_value(json!({
        "title": "Task",
        "prompt": "p",
        "spaceId": space,
    }))
    .unwrap();
    submit_definition_at(hub, key, definition, created_at_ms).await
}

async fn submit_manual_at(hub: &Hub, key: &str, space: &str, created_at_ms: i64) -> TaskId {
    let definition: TaskDefinition = serde_json::from_value(json!({
        "title": "Multi-round Task",
        "prompt": "p",
        "spaceId": space,
        "execution": { "completionPolicy": "manual" },
    }))
    .unwrap();
    submit_definition_at(hub, key, definition, created_at_ms).await
}

async fn claim(store: &HubStore, worker: &WorkerId, task_id: &TaskId, slot: &str, now_ms: i64) {
    store
        .claim_task(
            worker.clone(),
            ClaimTaskRequest {
                task_id: task_id.clone(),
                slot_id: slot.into(),
                executor_kind: None,
                capabilities: Vec::new(),
            },
            now_ms,
        )
        .await
        .unwrap();
}

async fn lifecycle(
    store: &HubStore,
    worker: &WorkerId,
    task_id: &TaskId,
    seq: u64,
    observed_at_ms: i64,
    event: LifecycleEvent,
) {
    store
        .report_lifecycle(
            worker.clone(),
            task_id.clone(),
            LifecycleReport {
                seq,
                observed_at_ms,
                event,
            },
            observed_at_ms,
        )
        .await
        .unwrap();
}

async fn usage(
    store: &HubStore,
    worker: &WorkerId,
    task_id: &TaskId,
    round: u32,
    observed_at_ms: i64,
    usage: Usage,
) {
    store
        .record_round_result(
            worker.clone(),
            task_id.clone(),
            round,
            RoundResultReport {
                observed_at_ms,
                text: None,
                usage: Some(usage),
                tool_duration_ms: None,
                tool_call_count: None,
                tool_error_count: None,
            },
            observed_at_ms,
        )
        .await
        .unwrap();
}

fn zero_safe_tokens() -> Value {
    json!({
        "inputTokens": null,
        "outputTokens": null,
        "cacheReadTokens": null,
        "cacheWriteTokens": null,
        "reasoningTokens": null,
        "cacheHitRate": null
    })
}

fn assert_zero_safe_cohort(body: &Value) {
    assert_eq!(
        body["tasks"],
        json!({"total": 0, "finished": 0, "failed": 0, "cancelled": 0})
    );
    assert_eq!(
        body["rounds"],
        json!({
            "total": 0,
            "durationMs": {"median": null, "p90": null, "max": null},
            "toolDurationMs": null,
            "toolCallCount": null,
            "toolErrorCount": null,
            "toolLatencyShare": null,
            "toolErrorRate": null
        })
    );
    assert_eq!(body["tokens"], zero_safe_tokens());
    assert_eq!(body["workers"], json!([]));
}

/// Seed two Workers and five execution Tasks across two Spaces at controlled timestamps.
async fn seed_fixture(hub: &Hub) -> (TaskId, TaskId, TaskId, TaskId, TaskId) {
    let created_space = hub
        .post_admin("/v1/spaces", None, Some(r#"{"id":"ops","name":"Ops"}"#))
        .await;
    assert_eq!(created_space.0, 201, "{}", created_space.1);

    let worker_a = WorkerId::new(WORKER_A).unwrap();
    let worker_b = WorkerId::new(WORKER_B).unwrap();
    for (worker, token) in [(&worker_a, "worker-a-token"), (&worker_b, "worker-b-token")] {
        hub.store()
            .pair_with_credential(worker.clone(), token.to_string(), T0)
            .await
            .unwrap();
        let inventory: WorkerInventory = serde_json::from_value(json!({
            "slots": 2,
            "capabilities": [],
            "executors": [{ "kind": "claude", "models": [] }],
        }))
        .unwrap();
        hub.store()
            .record_inventory(worker.clone(), inventory, T0)
            .await
            .unwrap();
        hub.store()
            .approve_worker(worker.clone(), T0)
            .await
            .unwrap();
        hub.store()
            .put_space_grant(
                SpaceId::new("ops"),
                worker.clone(),
                protocol::PutSpaceGrantRequest {
                    level: SpaceAccessLevel::Collaborate,
                },
                T0,
            )
            .await
            .unwrap();
    }

    // T1: finished in general, old, Worker A, one settled Round.
    let t1 = submit_at(hub, "t1", "general", T0).await;
    claim(hub.store(), &worker_a, &t1, "slot-1", T0).await;
    lifecycle(
        hub.store(),
        &worker_a,
        &t1,
        1,
        T0 + 1_000,
        LifecycleEvent::Begin {
            round_number: 1,
            request_id: None,
        },
    )
    .await;
    lifecycle(
        hub.store(),
        &worker_a,
        &t1,
        2,
        T0 + 11_000,
        LifecycleEvent::Settle {
            round_number: 1,
            reason: RoundEndReason::Idle,
        },
    )
    .await;
    usage(
        hub.store(),
        &worker_a,
        &t1,
        1,
        T0 + 11_000,
        Usage {
            input_tokens: Some(100),
            output_tokens: Some(50),
            cache_read_tokens: Some(300),
            cache_write_tokens: Some(10),
            reasoning_tokens: None,
        },
    )
    .await;
    lifecycle(
        hub.store(),
        &worker_a,
        &t1,
        3,
        T0 + 11_000,
        LifecycleEvent::Finish,
    )
    .await;

    // T2: failed in ops, Worker A, one settled Round plus one open Round, partial usage.
    let t2 = submit_at(hub, "t2", "ops", T0 + 1_000).await;
    claim(hub.store(), &worker_a, &t2, "slot-1", T0 + 1_000).await;
    lifecycle(
        hub.store(),
        &worker_a,
        &t2,
        1,
        T0 + 2_000,
        LifecycleEvent::Begin {
            round_number: 1,
            request_id: None,
        },
    )
    .await;
    lifecycle(
        hub.store(),
        &worker_a,
        &t2,
        2,
        T0 + 5_000,
        LifecycleEvent::Settle {
            round_number: 1,
            reason: RoundEndReason::Terminated,
        },
    )
    .await;
    usage(
        hub.store(),
        &worker_a,
        &t2,
        1,
        T0 + 5_000,
        Usage {
            input_tokens: None,
            output_tokens: Some(10),
            cache_read_tokens: None,
            cache_write_tokens: None,
            reasoning_tokens: None,
        },
    )
    .await;
    lifecycle(
        hub.store(),
        &worker_a,
        &t2,
        3,
        T0 + 5_000,
        LifecycleEvent::Finish,
    )
    .await;

    // T3: cancelled in ops, Worker B, one settled Round with observed zeroes.
    let t3 = submit_at(hub, "t3", "ops", T0 + 2_000).await;
    claim(hub.store(), &worker_b, &t3, "slot-1", T0 + 2_000).await;
    lifecycle(
        hub.store(),
        &worker_b,
        &t3,
        1,
        T0 + 7_000,
        LifecycleEvent::Begin {
            round_number: 1,
            request_id: None,
        },
    )
    .await;
    hub.store()
        .cancel_task(
            "cancel-t3".into(),
            t3.clone(),
            CancelTaskRequest { reason: None },
            Coordinator::admin(),
            T0 + 7_500,
        )
        .await
        .unwrap();
    lifecycle(
        hub.store(),
        &worker_b,
        &t3,
        2,
        T0 + 9_000,
        LifecycleEvent::Settle {
            round_number: 1,
            reason: RoundEndReason::Cancelled,
        },
    )
    .await;
    usage(
        hub.store(),
        &worker_b,
        &t3,
        1,
        T0 + 9_000,
        Usage {
            input_tokens: Some(0),
            output_tokens: Some(0),
            cache_read_tokens: Some(0),
            cache_write_tokens: Some(0),
            reasoning_tokens: Some(0),
        },
    )
    .await;
    lifecycle(
        hub.store(),
        &worker_b,
        &t3,
        3,
        T0 + 9_000,
        LifecycleEvent::Finish,
    )
    .await;

    // T4: queued in ops, unclaimed.
    let t4 = submit_at(hub, "t4", "ops", T0 + 3_000).await;

    // T5: finished in general, Worker B, zero Rounds (definite no-launch).
    let t5 = submit_at(hub, "t5", "general", T0 + 4_000).await;
    claim(hub.store(), &worker_b, &t5, "slot-1", T0 + 4_000).await;
    lifecycle(
        hub.store(),
        &worker_b,
        &t5,
        1,
        T0 + 4_500,
        LifecycleEvent::Rejected { request_id: None },
    )
    .await;
    lifecycle(
        hub.store(),
        &worker_b,
        &t5,
        2,
        T0 + 4_500,
        LifecycleEvent::Finish,
    )
    .await;

    (t1, t2, t3, t4, t5)
}

#[tokio::test]
async fn empty_database_returns_zero_safe_analytics() {
    let hub = start().await;
    let (status, body) = hub.get_admin("/v1/stats/usage").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["sinceMs"], Value::Null);
    assert_eq!(body["spaceId"], Value::Null);
    assert_zero_safe_cohort(&body);
}

#[tokio::test]
async fn empty_and_unknown_spaces_return_zero_safe_analytics() {
    let hub = start().await;
    let created = hub
        .post_admin("/v1/spaces", None, Some(r#"{"id":"quiet","name":"Quiet"}"#))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);

    for space in ["quiet", "not-created"] {
        let (status, body) = hub
            .get_admin(&format!("/v1/stats/usage?spaceId={space}"))
            .await;
        assert_eq!(status, 200, "{space}: {body}");
        assert_eq!(body["spaceId"], space);
        assert_eq!(body["sinceMs"], Value::Null);
        assert_zero_safe_cohort(&body);
    }
}

#[tokio::test]
async fn aggregates_tasks_rounds_tokens_durations_and_workers() {
    let hub = start().await;
    let (_t1, _t2, _t3, _t4, _t5) = seed_fixture(&hub).await;

    let (status, body) = hub.get_admin("/v1/stats/usage").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["sinceMs"], Value::Null);
    assert_eq!(body["spaceId"], Value::Null);
    assert_eq!(
        body["tasks"],
        json!({"total": 5, "finished": 2, "failed": 1, "cancelled": 1})
    );
    assert_eq!(
        body["rounds"],
        json!({
            "total": 3,
            "durationMs": {"median": 3_000, "p90": 10_000, "max": 10_000},
            "toolDurationMs": null,
            "toolCallCount": null,
            "toolErrorCount": null,
            "toolLatencyShare": null,
            "toolErrorRate": null
        })
    );
    assert_eq!(
        body["tokens"],
        json!({
            "inputTokens": 100,
            "outputTokens": 60,
            "cacheReadTokens": 300,
            "cacheWriteTokens": 10,
            "reasoningTokens": 0,
            "cacheHitRate": 0.75
        })
    );
    let workers = body["workers"].as_array().unwrap();
    assert_eq!(workers.len(), 2);
    assert_eq!(workers[0]["workerId"], WORKER_A);
    assert_eq!(workers[0]["tasks"], 2);
    assert_eq!(workers[0]["tokens"]["inputTokens"], 100);
    assert_eq!(workers[0]["tokens"]["cacheHitRate"], 0.75);
    assert_eq!(workers[1]["workerId"], WORKER_B);
    assert_eq!(workers[1]["tasks"], 2);
    assert_eq!(workers[1]["tokens"]["inputTokens"], 0);
    assert_eq!(workers[1]["tokens"]["cacheHitRate"], Value::Null);
}

#[tokio::test]
async fn space_and_since_filters_select_the_same_task_cohort() {
    let hub = start().await;
    let (_t1, _t2, _t3, _t4, _t5) = seed_fixture(&hub).await;

    let (status, ops) = hub.get_admin("/v1/stats/usage?spaceId=ops").await;
    assert_eq!(status, 200, "{ops}");
    assert_eq!(ops["spaceId"], "ops");
    assert_eq!(
        ops["tasks"],
        json!({"total": 3, "finished": 0, "failed": 1, "cancelled": 1})
    );
    assert_eq!(ops["rounds"]["total"], 2);
    assert_eq!(ops["rounds"]["durationMs"]["median"], 2_000);
    assert_eq!(ops["rounds"]["durationMs"]["p90"], 3_000);
    assert_eq!(ops["tokens"]["inputTokens"], 0);
    assert_eq!(ops["tokens"]["outputTokens"], 10);
    assert_eq!(ops["tokens"]["cacheHitRate"], Value::Null);
    assert_eq!(ops["workers"].as_array().unwrap().len(), 2);

    // The RFC3339 bound is T0 + 2000, inclusive, selecting T3, T4, and T5.
    let (status, recent) = hub
        .get_admin("/v1/stats/usage?since=2025-11-25T11:26:42Z")
        .await;
    assert_eq!(status, 200, "{recent}");
    assert_eq!(recent["sinceMs"], T0 + 2_000);
    assert_eq!(
        recent["tasks"],
        json!({"total": 3, "finished": 1, "failed": 0, "cancelled": 1})
    );
    assert_eq!(recent["rounds"]["total"], 1);
    assert_eq!(recent["rounds"]["durationMs"]["median"], 2_000);
    let workers = recent["workers"].as_array().unwrap();
    assert_eq!(workers.len(), 1);
    assert_eq!(workers[0]["workerId"], WORKER_B);
    assert_eq!(workers[0]["tasks"], 2);

    // One millisecond after T3's creation time excludes T3 while keeping T4 and T5.
    let (status, after_boundary) = hub
        .get_admin("/v1/stats/usage?since=2025-11-25T11:26:42.001Z")
        .await;
    assert_eq!(status, 200, "{after_boundary}");
    assert_eq!(after_boundary["sinceMs"], T0 + 2_001);
    assert_eq!(
        after_boundary["tasks"],
        json!({"total": 2, "finished": 1, "failed": 0, "cancelled": 0})
    );
    assert_eq!(after_boundary["rounds"]["total"], 0);
    assert_eq!(
        after_boundary["rounds"]["durationMs"],
        json!({"median": null, "p90": null, "max": null})
    );
    assert_eq!(after_boundary["tokens"], zero_safe_tokens());
    let workers = after_boundary["workers"].as_array().unwrap();
    assert_eq!(workers.len(), 1);
    assert_eq!(workers[0]["workerId"], WORKER_B);
    assert_eq!(workers[0]["tasks"], 1);

    let (status, combined) = hub
        .get_admin("/v1/stats/usage?spaceId=ops&since=2025-11-25T11:26:42Z")
        .await;
    assert_eq!(status, 200, "{combined}");
    assert_eq!(combined["tasks"]["total"], 2);
    assert_eq!(combined["tasks"]["cancelled"], 1);
    assert_eq!(combined["rounds"]["total"], 1);

    // A relative duration is resolved against the Hub clock; the old fixture is outside it.
    let (status, empty) = hub.get_admin("/v1/stats/usage?since=24h").await;
    assert_eq!(status, 200, "{empty}");
    let since_ms = empty["sinceMs"].as_i64().unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    assert!((now - since_ms - 86_400_000).abs() < 5_000, "{since_ms}");
    assert_eq!(empty["tasks"]["total"], 0);
    assert_eq!(empty["tokens"]["cacheHitRate"], Value::Null);
}

#[tokio::test]
async fn multi_round_task_aggregates_partial_tokens_and_nearest_rank_percentiles() {
    let hub = start().await;
    let worker = WorkerId::new(WORKER_A).unwrap();
    hub.store()
        .pair_with_credential(worker.clone(), "worker-a-token".into(), T0)
        .await
        .unwrap();
    let inventory: WorkerInventory = serde_json::from_value(json!({
        "slots": 1,
        "capabilities": [],
        "executors": [{ "kind": "claude", "models": [] }],
    }))
    .unwrap();
    hub.store()
        .record_inventory(worker.clone(), inventory, T0)
        .await
        .unwrap();
    hub.store()
        .approve_worker(worker.clone(), T0)
        .await
        .unwrap();

    let task = submit_manual_at(&hub, "multi-round", "general", T0).await;
    claim(hub.store(), &worker, &task, "slot-1", T0).await;

    // Sorted durations are 1, 2, 4, ..., 524288 ms. Nearest-rank p50 is 512 and p90 is
    // 131072; linear interpolation would instead produce 768 and 152043.5.
    let exponents = [
        16, 2, 9, 19, 5, 12, 0, 18, 7, 14, 3, 10, 1, 6, 13, 4, 11, 8, 17, 15,
    ];
    let mut seq = 0_u64;
    let mut clock = T0;
    for (index, exponent) in exponents.iter().enumerate() {
        let round = index as u32 + 1;
        let duration_ms = 1_i64 << exponent;
        clock += 10;
        seq += 1;
        lifecycle(
            hub.store(),
            &worker,
            &task,
            seq,
            clock,
            LifecycleEvent::Begin {
                round_number: round,
                request_id: (round > 1).then(|| format!("request-{round}")),
            },
        )
        .await;
        clock += duration_ms;
        seq += 1;
        lifecycle(
            hub.store(),
            &worker,
            &task,
            seq,
            clock,
            LifecycleEvent::Settle {
                round_number: round,
                reason: RoundEndReason::Idle,
            },
        )
        .await;
        if round == 1 {
            usage(
                hub.store(),
                &worker,
                &task,
                round,
                clock,
                Usage {
                    input_tokens: Some(100),
                    output_tokens: None,
                    cache_read_tokens: Some(50),
                    cache_write_tokens: None,
                    reasoning_tokens: Some(7),
                },
            )
            .await;
        } else if round == 2 {
            usage(
                hub.store(),
                &worker,
                &task,
                round,
                clock,
                Usage {
                    input_tokens: Some(25),
                    output_tokens: Some(5),
                    cache_read_tokens: Some(150),
                    cache_write_tokens: Some(0),
                    reasoning_tokens: None,
                },
            )
            .await;
        }
        clock += 1;
    }

    // Leave one additional Round open: it counts toward rounds.total but not percentiles.
    seq += 1;
    clock += 10;
    lifecycle(
        hub.store(),
        &worker,
        &task,
        seq,
        clock,
        LifecycleEvent::Begin {
            round_number: 21,
            request_id: Some("request-21".into()),
        },
    )
    .await;

    let (status, body) = hub.get_admin("/v1/stats/usage").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["tasks"],
        json!({"total": 1, "finished": 0, "failed": 0, "cancelled": 0})
    );
    assert_eq!(body["rounds"]["total"], 21);
    assert_eq!(
        body["rounds"]["durationMs"],
        json!({"median": 512, "p90": 131_072, "max": 524_288})
    );
    assert_eq!(
        body["tokens"],
        json!({
            "inputTokens": 125,
            "outputTokens": 5,
            "cacheReadTokens": 200,
            "cacheWriteTokens": 0,
            "reasoningTokens": 7,
            "cacheHitRate": 200.0 / 325.0
        })
    );
    let workers = body["workers"].as_array().unwrap();
    assert_eq!(workers.len(), 1);
    assert_eq!(workers[0]["workerId"], WORKER_A);
    assert_eq!(workers[0]["tasks"], 1);
    assert_eq!(workers[0]["tokens"], body["tokens"]);
}

#[tokio::test]
async fn requires_global_reader_and_validates_query_parameters() {
    let hub = start().await;
    let worker_id = WorkerId::new("000000000000000B").unwrap();
    hub.store()
        .pair_with_credential(worker_id.clone(), "worker-token".into(), T0)
        .await
        .unwrap();

    let unauth = hub
        .request("GET", "/v1/stats/usage", None, None, None)
        .await;
    assert_eq!(unauth.0, 401, "{}", unauth.1);
    let worker = hub.get_as("/v1/stats/usage", "worker-token").await;
    assert_eq!(worker.0, 403, "{}", worker.1);
    assert_eq!(worker.1["requiredTier"], "owner");

    hub.set_tier(worker_id.as_str(), "owner").await;
    let owner = hub.get_as("/v1/stats/usage", "worker-token").await;
    assert_eq!(owner.0, 200, "{}", owner.1);

    for tier in ["readonly", "owner"] {
        let (status, issued) = hub
            .post_admin(
                "/v1/admin/credentials",
                None,
                Some(&json!({ "tier": tier }).to_string()),
            )
            .await;
        assert_eq!(status, 201, "{issued}");
        let reader = hub
            .get_as("/v1/stats/usage", issued["credential"].as_str().unwrap())
            .await;
        assert_eq!(reader.0, 200, "{tier}: {}", reader.1);
    }

    for (query, param) in [
        ("spaceId=bad%20space", "spaceId"),
        ("since=bogus", "since"),
        ("since=0h", "since"),
        ("spaceId=ops&spaceId=general", "spaceId"),
        ("bogus=1", "bogus"),
    ] {
        let (status, body) = hub.get_admin(&format!("/v1/stats/usage?{query}")).await;
        assert_eq!(status, 400, "{query}: {body}");
        assert_eq!(body["error"], "InvalidInput", "{query}: {body}");
        assert_eq!(body["param"], param, "{query}: {body}");
    }
}

#[tokio::test]
async fn usage_stats_exposes_tool_metrics_and_derived_rates() {
    let hub = start().await;
    let (t1, _t2, _t3, _t4, _t5) = seed_fixture(&hub).await;
    let worker_a = WorkerId::new(WORKER_A).unwrap();
    hub.store()
        .record_round_result(
            worker_a,
            t1.clone(),
            1,
            RoundResultReport {
                observed_at_ms: T0 + 11_000,
                text: None,
                usage: None,
                tool_duration_ms: Some(2_500),
                tool_call_count: Some(4),
                tool_error_count: Some(1),
            },
            T0 + 11_000,
        )
        .await
        .unwrap();
    let (status, body) = hub.get_admin("/v1/stats/usage").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["rounds"]["toolDurationMs"], 2_500);
    assert_eq!(body["rounds"]["toolCallCount"], 4);
    assert_eq!(body["rounds"]["toolErrorCount"], 1);
    assert_eq!(body["rounds"]["toolLatencyShare"], 0.25);
    assert_eq!(body["rounds"]["toolErrorRate"], 0.25);
}
