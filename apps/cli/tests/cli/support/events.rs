//! Finite SSE stream to exercise replay, reconnect, and snapshot refresh.

use std::collections::HashMap;

use axum::response::IntoResponse;
use serde_json::{json, Value};

/// Build an SSE response for the stub Hub.
///
/// With scripted `frames`, matching frames (those newer than `after_event`) are emitted
/// verbatim; otherwise two deterministic events are generated, continuing after
/// `after_event` so resumable clients advance without duplicates.
pub(crate) fn events_response(
    frames: Option<Vec<Value>>,
    query: &HashMap<String, String>,
) -> impl IntoResponse {
    let after = query
        .get("after_event")
        .and_then(|raw| raw.parse::<u64>().ok());
    let epoch = query
        .get("epoch")
        .cloned()
        .unwrap_or_else(|| "test-epoch".to_string());
    let events: Vec<Value> = match frames {
        Some(frames) => frames
            .into_iter()
            .filter(|event| {
                after.is_none_or(|after| event["eventSeq"].as_u64().is_none_or(|seq| seq > after))
            })
            .collect(),
        None => {
            let base = after.map_or(1, |after| after + 1);
            (base..base + 2)
                .map(|seq| {
                    json!({
                        "kind": if seq % 2 == 1 { "task.updated" } else { "task.queued" },
                        "createdAtMs": seq,
                        "payload": {},
                        "eventSeq": seq,
                        "epochId": epoch,
                    })
                })
                .collect()
        }
    };
    let mut body = String::new();
    for event in events {
        let kind = event["kind"].as_str().unwrap_or("task.updated");
        body.push_str(&format!("event: {kind}\ndata: {event}\n\n"));
    }
    ([("content-type", "text/event-stream")], body)
}
