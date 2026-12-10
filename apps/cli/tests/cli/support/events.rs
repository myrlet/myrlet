//! Stub event-stream responses.
#![allow(unused_imports)]

use axum::body::Body;
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::json;

use crate::support::harness::{EventsMode, Hub};

pub(crate) async fn events_route(hub: Hub, headers: axum::http::HeaderMap) -> Response {
    let last_event_id = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    let mode = *hub.events_mode.lock().unwrap();
    let request = {
        let mut count = hub.events_requests.lock().unwrap();
        *count += 1;
        *count
    };
    match mode {
        EventsMode::Replay => events_body(&[42, 43]),
        EventsMode::Resume => {
            if last_event_id == Some(43) {
                events_body(&[44])
            } else {
                events_body(&[42, 43])
            }
        }
        EventsMode::ExpireFirst => {
            if request == 1 {
                gone()
            } else {
                events_body(&[45])
            }
        }
        EventsMode::Quiet => quiet_body(),
        EventsMode::UnrelatedThenTerminal => {
            if request == 1 {
                event_response(&[(100, "task.created", Some("PE2AJFQ4G14W562Z"))])
            } else {
                terminal_event(&hub, 101)
            }
        }
        EventsMode::TerminalOnFirstEvent => terminal_event(&hub, 101),
        EventsMode::ExpireAfterTerminal => {
            finish_target(&hub);
            gone()
        }
        EventsMode::TransientFailure => {
            if request == 1 {
                // The target turns terminal while the stream is open; the unrelated
                // event still advances the cursor before the body fails.
                finish_target(&hub);
                transient_event(&[(100, "task.created", Some("PE2AJFQ4G14W562Z"))])
            } else {
                terminal_event(&hub, 101)
            }
        }
    }
}

/// Record the targeted Task's configured terminal status in the stub.
fn finish_target(hub: &Hub) {
    if let Some((id, status)) = hub.targeted_task.lock().unwrap().clone() {
        hub.task_statuses.lock().unwrap().insert(id, status);
    }
}

/// Finish `targeted_task` and answer with its terminal lifecycle event.
fn terminal_event(hub: &Hub, seq: u64) -> Response {
    finish_target(hub);
    let (id, status) = hub
        .targeted_task
        .lock()
        .unwrap()
        .clone()
        .expect("targeted_task must be configured for a terminal event mode");
    let kind = if status == "cancelled" {
        "task.cancelled"
    } else {
        "task.finished"
    };
    event_response(&[(seq, kind, Some(id.as_str()))])
}

/// The Hub's documented `410 CursorExpired` refusal. An empty body would be an ordinary
/// HTTP error rather than the cursor re-anchor signal, so the stub sends the real payload.
fn gone() -> Response {
    Response::builder()
        .status(StatusCode::GONE)
        .header("content-type", "application/json")
        .body(Body::from(
            r#"{"error":"CursorExpired","message":"the event cursor fell outside retention"}"#,
        ))
        .unwrap()
}

/// A stream that never sends a frame and never ends.
fn quiet_body() -> Response {
    let stream = futures::stream::pending::<Result<String, std::io::Error>>();
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .body(Body::from_stream(stream))
        .unwrap()
}

pub(crate) fn events_body(seqs: &[u64]) -> Response {
    let events: Vec<(u64, &str, Option<&str>)> = seqs
        .iter()
        .map(|seq| (*seq, "task.created", None))
        .collect();
    event_response(&events)
}

/// One SSE body carrying `(seq, kind, taskId)` invalidation events.
pub(crate) fn event_response(events: &[(u64, &str, Option<&str>)]) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .body(Body::from(event_frames(events)))
        .unwrap()
}

/// One SSE body carrying `events`, then a transport failure that ends the stream.
fn transient_event(events: &[(u64, &str, Option<&str>)]) -> Response {
    let body = event_frames(events).into_bytes();
    // Yield the frame first, then fail after a short pause so the frame has certainly
    // reached the client before the connection drops.
    let stream = futures::stream::unfold(0u8, move |state| {
        let body = body.clone();
        async move {
            match state {
                0 => Some((Ok::<Vec<u8>, std::io::Error>(body), 1)),
                1 => {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    Some((
                        Err(std::io::Error::new(
                            std::io::ErrorKind::ConnectionReset,
                            "connection reset",
                        )),
                        2,
                    ))
                }
                _ => None,
            }
        }
    });
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .body(Body::from_stream(stream))
        .unwrap()
}

/// Serialize `events` as `data:` frames.
fn event_frames(events: &[(u64, &str, Option<&str>)]) -> String {
    let mut body = String::new();
    for (seq, kind, task_id) in events {
        let payload = match task_id {
            Some(id) => json!({ "taskId": id }),
            None => json!({}),
        };
        let event = json!({
            "seq": seq,
            "kind": kind,
            "createdAtMs": seq,
            "payload": payload,
        });
        body.push_str(&format!("data: {event}\n\n"));
    }
    body
}
