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
                Response::builder()
                    .status(StatusCode::GONE)
                    .body(Body::empty())
                    .unwrap()
            } else {
                events_body(&[45])
            }
        }
    }
}

pub(crate) fn events_body(seqs: &[u64]) -> Response {
    let mut body = String::new();
    for seq in seqs {
        let event = json!({
            "seq": seq,
            "kind": "task.created",
            "createdAtMs": seq,
            "payload": {},
        });
        body.push_str(&format!("data: {event}\n\n"));
    }
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .body(Body::from(body.into_bytes()))
        .unwrap()
}
