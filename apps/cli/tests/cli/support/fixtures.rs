//! Static Hub responses and temporary fixture files.
#![allow(unused_imports)]

use std::io::Write;

use serde_json::{json, Value};

pub(crate) fn claim() -> Value {
    json!({
        "claimedWorkerId": "wkr_000000000000",
        "slotId": "slot-1",
        "executorKind": "claude",
        "claimedAtMs": 30,
        "cancelState": null,
        "cancelReason": null,
    })
}

pub(crate) fn space_value(id: &str, name: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "createdAtMs": 1,
        "updatedAtMs": 2,
    })
}

pub(crate) fn task(status: &str, claim: Value) -> Value {
    let mut record = json!({
        "id":"task_01","rootTaskId":"task_01","depth":1,"status":status,
        "ownerWorkerId":"wkr_000000000000",
        "createdAtMs":10,"updatedAtMs":20,"finishedAtMs":null,
        "task":{
            "title":"Verify the build","prompt":"Run the test suite.",
            "routing": routing_value(),
            "execution":{"preferredSessionId":"sess_1"},
        },
        "blockedBy":[],
        "deliverable":{
            "summary":"wrapped up",
            "result":{"markdown":"# Findings\n\n- one","recordedAtMs":45,"sha256":"abc123"},
            "artifacts":[],
            "links":[]
        },
        "progress":[
            {"index":1,"title":"Build Worker","status":"done","estimateMin":10,"startedAtMs":1000,"endedAtMs":4000},
            {"index":2,"title":"Run tests","status":"running","detail":"Checking reconnect",
             "estimateMin":5,"startedAtMs":4000},
            {"index":3,"title":"Review results","status":"pending","estimateMin":2}
        ],
        "activityCount":3,
        "run":{
            "executorKind":"claude","model":"claude-sonnet","sessionId":"sess_1",
            "startedAtMs":100,"endedAtMs":200,
            "usage":{"inputTokens":1200,"outputTokens":340,"cacheReadTokens":0,
                     "cacheWriteTokens":null,"reasoningTokens":null}
        },
        "subtree":{"total":1,"draft":0,"held":1,"queued":0,"dispatched":0,"finished":0,"cancelled":0}
    });
    if let Value::Object(object) = &mut record {
        match claim {
            Value::Object(fields) => object.extend(fields),
            _ => {
                for field in [
                    "claimedWorkerId",
                    "slotId",
                    "executorKind",
                    "claimedAtMs",
                    "cancelState",
                    "cancelReason",
                ] {
                    object.insert(field.into(), Value::Null);
                }
            }
        }
    }
    record
}

/// The stored routing a Task read returns; a routing edit merges onto this in the CLI.
pub(crate) fn routing_value() -> Value {
    json!({
        "requiredCapabilities": ["docker"],
        "preferredWorkerId": "wkr_00000000000A",
        "preferredRole": "builder",
        "preferredExecutorKind": "claude",
    })
}

pub(crate) fn task_read(status: &str, claim: Value) -> Value {
    json!({ "task": task(status, claim), "summary": null, "related": [] })
}

pub(crate) fn stats_value() -> Value {
    json!({
        "generatedAtMs":100,
        "workers":{"online":1,"offline":0,"pendingApproval":0},
        "tasks":{"draft":0,"held":0,"queued":1,"dispatched":0,"finished":0,"cancelled":0},
        "totals":{"tasks":1},
        "queued":{"count":1,"oldestQueuedForMs":100,"dependencyReady":1}
    })
}

pub(crate) fn task_list() -> Value {
    json!({
        "tasks":[{
            "id":"task_01","parentTaskId":null,"rootTaskId":"task_01","depth":1,
            "sourceTaskId":null,"dependencies":[],"blockedBy":[],"spaceId":"general",
            "title":"Verify the build","status":"held","createdAtMs":10,
            "updatedAtMs":20,"finishedAtMs":null,
            "claimedWorkerId":null,"slotId":null,"executorKind":null,
            "progressSummary":{"resolvedSteps":1,"totalSteps":3,"percentage":33},"activityCount":2,
            "subtree":{"total":1,"draft":0,"held":1,"queued":0,"dispatched":0,"finished":0,"cancelled":0}
        }],
        "totalTasks":1,"truncated":false,"nextCursor":null,"eventCursor":41
    })
}

pub(crate) fn snapshot_value() -> Value {
    json!({
        "schemaVersion":"myrlet.snapshot/v1","generatedAtMs":100,"eventCursor":41,
        "tasksTruncated":false,"totalTasks":1,"workers":[],
        "tasks":[]
    })
}

pub(crate) fn worker_value() -> Value {
    json!({
        "workerId":"wkr_000000000000","online":true,"revoked":false,"approval":"approved",
        "permissionTier":"worker","lastSeenAtMs":null,"activeTasks":0,
        "inventory":{"slots":4,"capabilities":["docker"],"executors":[{"kind":"claude","models":["claude-sonnet-5-5"]},{"kind":"codex","models":[]}]},
        "unknownCapabilities":["gone"],
        "name":"builder","roles":["gpu"]
    })
}

pub(crate) fn worker_detail_value() -> Value {
    json!({
        "worker": worker_value(),
        "createdAtMs": 5,
        "rotatedAtMs": 6,
        "claimableTaskIds": ["task_02"],
    })
}

pub(crate) fn summary_only_read(id: &str) -> Value {
    json!({
        "task": null,
        "summary": {
            "id": id,
            "parentTaskId": null,
            "depth": 1,
            "dependencies": [],
            "blockedBy": [],
            "title": "Related work",
            "status": "queued",
        },
        "related": []
    })
}

/// Write a JSON fixture file that is removed when the returned handle drops.
pub(crate) fn temp_json(name: &str, contents: &str) -> tempfile::NamedTempFile {
    let mut file = tempfile::Builder::new()
        .prefix(&format!("myrlet-cli-{name}-"))
        .suffix(".json")
        .tempfile()
        .unwrap();
    file.write_all(contents.as_bytes()).unwrap();
    file
}

/// One `TaskControlReply` carrying a paused live state.
pub(crate) fn control_reply(
    task_id: &str,
    request_id: &str,
    operation: &str,
    outcome: &str,
    reason: Option<&str>,
) -> Value {
    let mut reply = json!({
        "taskId": task_id,
        "requestId": request_id,
        "operation": operation,
        "outcome": outcome,
        "state": {
            "capabilities": { "pause": true, "resume": true, "steer": false, "followUp": true, "pauseStopsTools": true },
            "condition": "paused", "turnActive": false, "waitDeadlineMs": 2_000_000, "waitRemainingMs": 90_000,
            "queuedMessages": 0, "heldMessages": 1
        }
    });
    if let Some(reason) = reason {
        reply["reason"] = json!(reason);
    }
    if operation == "append" {
        reply["delivery"] = json!("followUp");
    }
    reply
}
