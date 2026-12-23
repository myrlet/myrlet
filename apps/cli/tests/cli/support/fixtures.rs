//! Static Hub responses and temporary fixture files.
#![allow(unused_imports)]

use std::io::Write;

use serde_json::{json, Value};

pub(crate) fn claim() -> Value {
    json!({
        "claimedWorkerId": "0000000000000000",
        "slotId": "slot-1",
        "executorKind": "claude",
        "claimedAtMs": 30,
        "claimReleasedAtMs": null,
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
        "id":"R1DX502S605EFK24","rootTaskId":"R1DX502S605EFK24","depth":1,"kind":"execution","status":status,
        "ownerWorkerId":"0000000000000000",
        "createdAtMs":10,"updatedAtMs":20,"finishedAtMs":null,
        "workerOnline":true,"controlAvailable":false,
        "task":{
            "title":"Verify the build","prompt":"Run the test suite.",
            "routing": routing_value(),
            "execution":{"preferredModel":"model-1"},
        },
        "blockedBy":[],
        "deliverable":{
            "result":{"markdown":"# Findings\n\n- one","recordedAtMs":45,"sha256":"abc123"},
            "artifacts":[],
            "links":[]
        },
        "rounds":{
            "current":2,"observed":2,"settled":1,
            "completedSteps":1,"knownSteps":3,"activeMs":3000,
            "usage":{"inputTokens":1200,"outputTokens":340,"cacheReadTokens":0,
                     "cacheWriteTokens":null,"reasoningTokens":null}
        },
        "activityCount":3,
        "run":{
            "executorKind":"claude","model":"claude-sonnet","sessionId":"sess_1",
            "startedAtMs":100,"endedAtMs":200,"endOutcome":"completed"
        },
        "subtree":{"total":1,"draft":0,"held":1,"queued":0,"starting":0,"running":0,"idle":0,"closing":0,"finished":0,"failed":0,"cancelled":0}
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
                    "claimReleasedAtMs",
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
        "preferredWorkerId": "00000000000A0000",
        "preferredExecutorKind": "claude",
    })
}

pub(crate) fn task_read(status: &str, claim: Value) -> Value {
    json!({ "task": task(status, claim), "related": [] })
}

pub(crate) fn stats_value() -> Value {
    json!({
        "generatedAtMs":100,
        "workers":{"online":1,"offline":0,"pendingApproval":0},
        "tasks":{"draft":0,"held":0,"queued":1,"starting":0,"running":0,"idle":0,"closing":0,"finished":0,"failed":0,"cancelled":0},
        "totals":{"tasks":1},
        "queued":{"count":1,"oldestQueuedForMs":100,"dependencyReady":1}
    })
}

pub(crate) fn usage_stats_value() -> Value {
    json!({
        "generatedAtMs": 100,
        "sinceMs": 86_400_100,
        "spaceId": "general",
        "tasks": { "total": 4, "finished": 2, "failed": 1, "cancelled": 1 },
        "rounds": {
            "total": 5,
            "durationMs": { "median": 2_000, "p90": 4_000, "max": 4_000 }
        },
        "tokens": {
            "inputTokens": 300, "outputTokens": 100,
            "cacheReadTokens": 700, "cacheWriteTokens": 0,
            "reasoningTokens": null, "cacheHitRate": 0.7
        },
        "workers": [{
            "workerId": "0000000000000000",
            "tasks": 2,
            "tokens": {
                "inputTokens": 300, "outputTokens": 100,
                "cacheReadTokens": 700, "cacheWriteTokens": 0,
                "reasoningTokens": null, "cacheHitRate": 0.7
            }
        }]
    })
}

/// One Snapshot/List Task summary for fleet-wait stub scenarios.
pub(crate) fn fleet_task_summary(
    id: &str,
    status: &str,
    control_available: bool,
    settled: u32,
    observed: u32,
) -> Value {
    let current = if observed > settled {
        json!(observed)
    } else {
        Value::Null
    };
    json!({
        "id": id, "parentTaskId": null, "rootTaskId": id, "depth": 1,
        "sourceTaskId": null, "dependencies": [], "blockedBy": [], "spaceId": "general",
        "title": "Fleet Task", "kind": "execution", "status": status,
        "createdAtMs": 10, "updatedAtMs": 20, "finishedAtMs": null, "archivedAtMs": null,
        "claimedWorkerId": null, "slotId": null, "executorKind": null,
        "claimReleasedAtMs": null, "workerOnline": true, "controlAvailable": control_available,
        "cancelState": null,
        "rounds": {
            "current": current,
            "observed": observed, "settled": settled,
            "completedSteps": 0, "knownSteps": 0, "activeMs": 0, "usage": null
        },
        "activityCount": 0,
        "subtree": {
            "total": 1, "draft": 0, "held": 0, "queued": 0, "starting": 0,
            "running": 0, "idle": 0, "closing": 0, "finished": 0, "failed":0, "cancelled": 0
        }
    })
}

/// One Inbox message fixture.
pub(crate) fn inbox_message(id: &str, created_at_ms: i64, markdown: &str) -> Value {
    json!({
        "id": id,
        "senderWorkerId": "0000000000000000",
        "taskId": "VDEF9MW1430B91M0",
        "markdown": markdown,
        "createdAtMs": created_at_ms,
        "readAtMs": null
    })
}

pub(crate) fn task_list() -> Value {
    json!({
        "tasks":[{
            "id":"R1DX502S605EFK24","parentTaskId":null,"rootTaskId":"R1DX502S605EFK24","depth":1,
            "sourceTaskId":null,"dependencies":[],"blockedBy":[],"spaceId":"general",
            "title":"Verify the build","kind":"execution","status":"held","createdAtMs":10,
            "updatedAtMs":20,"finishedAtMs":null,
            "claimedWorkerId":null,"slotId":null,"executorKind":null,
            "rounds":{"current":null,"observed":1,"settled":1,"completedSteps":1,"knownSteps":3,"activeMs":1000,"usage":null},
            "activityCount":2,
            "subtree":{"total":1,"draft":0,"held":1,"queued":0,"starting":0,"running":0,"idle":0,"closing":0,"finished":0,"failed":0,"cancelled":0}
        }],
        "totalTasks":1,"truncated":false,"nextCursor":null
    })
}

/// One Role (Task Blueprint) fixture.
pub(crate) fn role_value(name: &str) -> Value {
    json!({
        "name": name,
        "description": "Reviews changes",
        "promptKey": "review",
        "spaceId": "general",
        "tags": ["review"],
        "routing": {
            "requiredCapabilities": ["docker"],
            "preferredWorkerId": null,
            "preferredExecutorKind": "claude"
        },
        "execution": {
            "preferredModel": "model-1",
            "timeoutSeconds": 1800,
            "completionPolicy": "manual",
            "parameters": {}
        },
        "createdAtMs": 1,
        "updatedAtMs": 2
    })
}

/// One standalone Schedule fixture.
pub(crate) fn schedule_value(id: &str, name: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "definition": {
            "kind": "execution",
            "clientRef": null,
            "parentTaskId": null,
            "sourceTaskId": null,
            "dependencies": [],
            "spaceId": "general",
            "tags": [],
            "title": "Scheduled task",
            "prompt": "Run the scheduled task",
            "input": null,
            "expectedOutput": null,
            "externalReferences": [],
            "routing": {},
            "execution": {},
            "metadata": {}
        },
        "nextTriggerAtMs": 1000,
        "repeatEverySeconds": null,
        "enabled": true,
        "createdByWorkerId": null,
        "createdAtMs": 10,
        "updatedAtMs": 20
    })
}

/// One ascending Round page.
pub(crate) fn round_page() -> Value {
    json!({
        "rounds":[
            {"taskId":"R1DX502S605EFK24","number":1,"startedAtMs":1000,"endedAtMs":2000,
             "reason":"idle","requestId":null,"usage":null,"completedSteps":1,"knownSteps":3,"hasResult":true},
            {"taskId":"R1DX502S605EFK24","number":2,"startedAtMs":3000,"endedAtMs":null,
             "reason":null,"requestId":"req_2","usage":null,"completedSteps":0,"knownSteps":2,"hasResult":false}
        ],
        "nextAfter":2
    })
}

/// One Round detail, flattening its summary beside Progress and Result.
pub(crate) fn round_detail() -> Value {
    json!({
        "taskId":"R1DX502S605EFK24","number":1,"startedAtMs":1000,"endedAtMs":2000,
        "reason":"idle","requestId":null,"usage":null,"completedSteps":1,"knownSteps":2,"hasResult":true,
        "progress":[
            {"index":1,"title":"Build Worker","status":"done","estimateMin":10,"startedAtMs":1000,"endedAtMs":1500},
            {"index":2,"title":"Run tests","status":"pending","estimateMin":5}
        ],
        "result":"# Round one"
    })
}

pub(crate) fn snapshot_value() -> Value {
    json!({
        "generatedAtMs":100,
        "tasksTruncated":false,"totalTasks":1,"workers":[],
        "tasks":[]
    })
}

pub(crate) fn worker_value() -> Value {
    json!({
        "workerId":"0000000000000000","online":true,"revoked":false,"approval":"approved",
        "permissionTier":"worker","draining":false,"lastSeenAtMs":null,"activeTasks":0,
        "inventory":{"slots":4,"capabilities":["docker"],"executors":[{"kind":"claude","models":["claude-sonnet-5-5"]},{"kind":"codex","models":[]}],"osFamily":"linux"},
        "unknownCapabilities":["gone"],
        "name":"builder"
    })
}

pub(crate) fn worker_detail_value() -> Value {
    json!({
        "worker": worker_value(),
        "createdAtMs": 5,
        "rotatedAtMs": 6,
        "claimableTaskIds": ["H0JDJ76PRKWAXKWK"],
    })
}

pub(crate) fn summary_only_read(id: &str) -> Value {
    json!({
        "summary": {
            "id": id,
            "parentTaskId": null,
            "depth": 1,
            "dependencies": [],
            "blockedBy": [],
            "title": "Related work",
            "kind":"execution", "status": "queued",
        },
        "related": []
    })
}

fn temp_fixture(name: &str, suffix: &str, contents: &str) -> tempfile::NamedTempFile {
    let mut file = tempfile::Builder::new()
        .prefix(&format!("myrlet-{name}-"))
        .suffix(suffix)
        .tempfile()
        .unwrap();
    file.write_all(contents.as_bytes()).unwrap();
    file
}

/// Write a JSON fixture file that is removed when the returned handle drops.
pub(crate) fn temp_json(name: &str, contents: &str) -> tempfile::NamedTempFile {
    temp_fixture(name, ".json", contents)
}

/// Write a YAML fixture file that is removed when the returned handle drops.
pub(crate) fn temp_yaml(name: &str, contents: &str) -> tempfile::NamedTempFile {
    temp_fixture(name, ".yaml", contents)
}

/// One `TaskControlReply` for a live append.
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
        "startsRound": false,
    });
    if let Some(reason) = reason {
        reply["reason"] = json!(reason);
    }
    reply
}

/// One accepted idle-input `TaskControlReply` anticipating the next Round.
pub(crate) fn control_reply_anticipating_round(
    task_id: &str,
    request_id: &str,
    round: u32,
) -> Value {
    json!({
        "taskId": task_id,
        "requestId": request_id,
        "operation": "append",
        "outcome": "accepted",
        "roundNumber": round,
        "startsRound": true,
    })
}

/// One accepted running-input `TaskControlReply` naming the already open Round.
pub(crate) fn control_reply_running_round(task_id: &str, request_id: &str, round: u32) -> Value {
    json!({
        "taskId": task_id,
        "requestId": request_id,
        "operation": "append",
        "outcome": "accepted",
        "roundNumber": round,
        "startsRound": false,
    })
}

/// Write an Admin credential file at the root of `home`, bound to `hub_origin`.
pub(crate) fn save_admin(home: &std::path::Path, hub_origin: &str, credential_id: &str) {
    let credentials = protocol::AdminCredentials {
        hub_origin: hub_origin.to_string(),
        credential_id: credential_id.to_string(),
        token: "stored-admin-token".to_string(),
    };
    protocol::save_admin_credentials(&home.join("credentials.json"), &credentials).unwrap();
}

/// Parse each output line as one JSON document.
pub(crate) fn json_lines(output: &str) -> Vec<Value> {
    output
        .lines()
        .map(|line| serde_json::from_str(line).expect("output line is JSON"))
        .collect()
}
