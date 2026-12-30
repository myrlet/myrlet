//! Targeted `watch`: wait for named Tasks without polling `show`.
//!
//! Every mode drives the stub Hub's authoritative Task state, so an assertion on the
//! decision object also proves which read observed it.

use std::time::Duration;

use crate::support::*;

mod attention;
mod events;
mod fleet_waits;
mod inbox_watch;
mod pagination;
mod resume;
mod resume_deadlines;
mod settled_wait;
mod targeted;
mod targeted_rounds;

fn set_status(hub: &Hub, id: &str, status: &str) {
    hub.task_statuses
        .lock()
        .unwrap()
        .insert(id.to_string(), status.to_string());
}

fn set_event_frames(hub: &Hub, frames: Vec<Value>) {
    *hub.event_frames.lock().unwrap() = Some(frames);
}

fn failed_settlement_frame(task_id: &str, created_at_ms: i64, seq: u64, epoch: &str) -> Value {
    json!({
        "kind": "task.lifecycle",
        "createdAtMs": created_at_ms,
        "payload": {
            "taskId": task_id,
            "kind": "settle",
            "status": "failed",
            "enteredFailed": true
        },
        "eventSeq": seq,
        "epochId": epoch,
    })
}

fn set_event_delay(hub: &Hub, delay: Duration) {
    *hub.event_delay_ms.lock().unwrap() = Some(delay.as_millis() as u64);
}

fn set_stats_delay(hub: &Hub, delay: Duration) {
    *hub.stats_delay.lock().unwrap() = Some(delay);
}

fn set_inbox_page_delay(hub: &Hub, delay: Duration) {
    *hub.inbox_page_delay.lock().unwrap() = Some(delay);
}

fn set_inbox_page_failures(hub: &Hub, failures: usize) {
    *hub.inbox_page_failures.lock().unwrap() = failures;
}

fn event_requests(hub: &Hub) -> usize {
    hub.all()
        .iter()
        .filter(|request| request.path == "/v1/events")
        .count()
}

fn task_reads(hub: &Hub, id: &str) -> usize {
    let path = format!("/v1/tasks/{id}");
    hub.all()
        .iter()
        .filter(|request| request.path == path)
        .count()
}

fn round_reads(hub: &Hub, id: &str) -> usize {
    let prefix = format!("/v1/tasks/{id}/rounds/");
    hub.all()
        .iter()
        .filter(|request| request.path.starts_with(&prefix))
        .count()
}

fn delay_task_read(hub: &Hub, id: &str, delay: Duration) {
    hub.task_read_delays
        .lock()
        .unwrap()
        .insert(id.to_string(), delay);
}

fn set_fleet_tasks(hub: &Hub, tasks: Vec<Value>) {
    *hub.fleet_tasks.lock().unwrap() = Some(tasks);
}

fn set_fleet_settled_received(hub: &Hub, id: &str, received_at_ms: i64) {
    let mut tasks = hub.fleet_tasks.lock().unwrap();
    let task = tasks
        .as_mut()
        .unwrap()
        .iter_mut()
        .find(|task| task["id"] == id)
        .expect("the fleet fixture has the Task");
    task["rounds"]["settledReceivedAtMs"] = json!(received_at_ms);
}

fn set_round_settled_received(hub: &Hub, id: &str, received_at_ms: i64) {
    hub.round_settled_received_at_ms
        .lock()
        .unwrap()
        .insert(id.to_string(), received_at_ms);
}

fn task_list_reads(hub: &Hub) -> usize {
    hub.all()
        .iter()
        .filter(|request| request.path.split('?').next() == Some("/v1/tasks"))
        .count()
}

fn seed_inbox(hub: &Hub, count: usize) -> Vec<String> {
    let ids: Vec<String> = (1..=count).map(|n| format!("msg_{n:032x}")).collect();
    // Return IDs in creation order, but serve the newest message first.
    let messages = ids
        .iter()
        .enumerate()
        .rev()
        .map(|(index, id)| inbox_message(id, 100 * (index as i64 + 1), "note"))
        .collect();
    set_inbox_messages(hub, messages);
    ids
}

fn message_ids(decision: &Value) -> Vec<&str> {
    decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect()
}

async fn watch_after(url: &str, until: &str, cursor: &str, timeout: &str) -> Value {
    let args = [
        "--json",
        "watch",
        "--until",
        until,
        "--after",
        cursor,
        "--timeout",
        timeout,
    ];
    let (out, err) = ok(&args, url).await;
    assert_eq!(err, "");
    parse_decision(&out)
}

fn set_inbox_messages(hub: &Hub, messages: Vec<Value>) {
    *hub.inbox_messages.lock().unwrap() = messages;
}

fn set_chat_messages(hub: &Hub, messages: Vec<Value>) {
    *hub.chat_messages.lock().unwrap() = Some(messages);
}

fn set_spaces(hub: &Hub, spaces: Vec<Value>) {
    *hub.spaces.lock().unwrap() = Some(spaces);
}

fn set_chat_page_size(hub: &Hub, size: usize) {
    *hub.chat_page_size.lock().unwrap() = Some(size);
}

fn set_chat_page_failures(hub: &Hub, failures: usize) {
    *hub.chat_page_failures.lock().unwrap() = failures;
}

fn set_chat_page_delay(hub: &Hub, delay: Duration) {
    *hub.chat_page_delay.lock().unwrap() = Some(delay);
}

fn set_chat_delay(hub: &Hub, delay: Duration) {
    *hub.chat_delay.lock().unwrap() = Some(delay);
}

fn set_workers(hub: &Hub, workers: Vec<Value>) {
    *hub.workers.lock().unwrap() = Some(workers);
}

fn set_terminal_at_ms(hub: &Hub, id: &str, terminal_at_ms: i64) {
    hub.task_terminal_at_ms
        .lock()
        .unwrap()
        .insert(id.to_string(), terminal_at_ms);
}

fn set_archived_at_ms(hub: &Hub, id: &str, archived_at_ms: i64) {
    hub.task_archived_at_ms
        .lock()
        .unwrap()
        .insert(id.to_string(), archived_at_ms);
}

fn chat_reads(hub: &Hub, space: &str) -> usize {
    let path = format!("/v1/spaces/{space}/messages");
    hub.all()
        .iter()
        .filter(|request| request.path.split('?').next() == Some(path.as_str()))
        .count()
}

fn worker_reads(hub: &Hub) -> usize {
    hub.all()
        .iter()
        .filter(|request| request.path == "/v1/workers")
        .count()
}

fn chat_message(id: &str, space_id: &str, created_at_ms: i64, mentions: &[&str]) -> Value {
    json!({
        "id": id,
        "spaceId": space_id,
        "senderKind": "task",
        "senderWorkerId": "0000000000000000",
        "taskId": "R1DX502S605EFK24",
        "markdown": "attention fixture",
        "createdAtMs": created_at_ms,
        "mentions": mentions,
        "deliveries": [],
        "inInbox": false,
        "visibility": "space"
    })
}

fn worker_entry(worker_id: &str, online: bool, approval: &str) -> Value {
    let mut worker = worker_value();
    worker["workerId"] = json!(worker_id);
    worker["online"] = json!(online);
    worker["approval"] = json!(approval);
    worker
}

fn inbox_reads(hub: &Hub) -> usize {
    hub.all()
        .iter()
        .filter(|request| request.path.split('?').next() == Some("/v1/inbox"))
        .count()
}

fn stats_reads(hub: &Hub) -> usize {
    hub.all()
        .iter()
        .filter(|request| request.path == "/v1/stats")
        .count()
}

/// Targeted stdout carries exactly one compact decision object; nothing else leaks.
fn parse_decision(out: &str) -> Value {
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines.len(),
        1,
        "targeted stdout must carry exactly one decision line: {out:?}"
    );
    serde_json::from_str(lines[0]).expect("the decision line is one JSON object")
}

async fn wait_while(pending: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while pending() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

const MYRLET_ATTENTION_ARGS: &[&str] = &[
    "--json",
    "watch",
    "--until",
    "attention",
    "--space",
    "myrlet",
    "--timeout",
    "5",
];

async fn resume_decision(url: &str, after_event: &str, until: &str, timeout: &str) -> Value {
    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            after_event,
            "--until",
            until,
            "--timeout",
            timeout,
        ],
        url,
    )
    .await;
    assert_eq!(err, "");
    parse_decision(&out)
}
