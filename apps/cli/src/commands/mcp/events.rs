//! Live Hub `/v1/events` subscription for stdio MCP `notifications/message` frames.
//!
//! The feed is best-effort: it starts only after a successful `initialize` and silently
//! degrades to tool-only mode when no usable credential is available or the Hub refuses the
//! stream. Reconnects resume from the last observed `eventSeq` and `epochId` with bounded
//! exponential backoff.

use std::path::Path;
use std::time::Duration;

use client::Client;
use protocol::{format_rfc3339_utc, EventName, HubStreamEvent, EVENT_RESYNC_REQUIRED};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::super::credential::{self, CredentialSource, SelectedCredential};
use super::super::Env;

const EVENT_CHANNEL_CAPACITY: usize = 256;
const INITIAL_RECONNECT_BACKOFF: Duration = Duration::from_millis(500);
const MAX_RECONNECT_BACKOFF: Duration = Duration::from_secs(10);

/// Owned credential-selection snapshot so the background task can outlive one `select!` turn.
struct EventSource {
    hub_url: String,
    hub_ca_file: Option<String>,
    admin_token: Option<String>,
    home: Option<String>,
    credential_mode: Option<String>,
}

impl EventSource {
    fn capture(env: &Env<'_>) -> Self {
        Self {
            hub_url: env.hub_url.to_owned(),
            hub_ca_file: env.hub_ca_file.map(str::to_owned),
            admin_token: env.admin_token.map(str::to_owned),
            home: env.home.map(str::to_owned),
            credential_mode: env.credential_mode.map(str::to_owned),
        }
    }

    async fn client(&self) -> Option<Client> {
        let source = CredentialSource {
            hub_url: &self.hub_url,
            admin_token: self.admin_token.as_deref(),
            home: self.home.as_deref(),
            credential_mode: self.credential_mode.as_deref(),
        };
        let selected = credential::select(&source, false).await.ok()?;
        let (base_url, token) = match selected {
            SelectedCredential::Admin { token, origin, .. } => (origin, token),
            SelectedCredential::Worker { token } => (self.hub_url.clone(), token),
        };
        Client::new_with_ca(&base_url, token, self.hub_ca_file.as_deref().map(Path::new)).ok()
    }
}

/// Bounded receiver of encoded `notifications/message` JSON-RPC frames.
pub(super) struct EventFeed {
    tx: Option<mpsc::Sender<Value>>,
    rx: mpsc::Receiver<Value>,
    active: bool,
    task: Option<JoinHandle<()>>,
}

impl EventFeed {
    pub(super) fn new() -> Self {
        let (tx, rx) = mpsc::channel(EVENT_CHANNEL_CAPACITY);
        Self {
            tx: Some(tx),
            rx,
            active: false,
            task: None,
        }
    }

    pub(super) fn start(&mut self, env: &Env<'_>) {
        if self.task.is_some() || self.tx.is_none() {
            return;
        }
        let Some(tx) = self.tx.take() else {
            return;
        };
        let source = EventSource::capture(env);
        self.active = true;
        self.task = Some(tokio::spawn(async move {
            if let Some(client) = source.client().await {
                pump(client, tx).await;
            }
        }));
    }

    pub(super) fn is_active(&self) -> bool {
        self.active
    }

    pub(super) async fn next(&mut self) -> Option<Value> {
        self.rx.recv().await
    }

    pub(super) fn close(&mut self) {
        self.active = false;
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Drop for EventFeed {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

struct Backoff {
    next: Duration,
}

impl Backoff {
    fn new() -> Self {
        Self {
            next: INITIAL_RECONNECT_BACKOFF,
        }
    }

    fn take(&mut self) -> Duration {
        let delay = self.next;
        self.next = (self.next * 2).min(MAX_RECONNECT_BACKOFF);
        delay
    }

    fn reset(&mut self) {
        self.next = INITIAL_RECONNECT_BACKOFF;
    }
}

async fn pump(client: Client, tx: mpsc::Sender<Value>) {
    let mut backoff = Backoff::new();
    let mut after_event: Option<u64> = None;
    let mut epoch: Option<String> = None;
    loop {
        if tx.is_closed() {
            return;
        }
        let mut stream = match client.open_events(after_event, epoch.as_deref()).await {
            Ok(stream) => stream,
            Err(error) if error.is_retryable() => {
                tokio::time::sleep(backoff.take()).await;
                continue;
            }
            // 401/403 and every other non-retryable failure silently degrade to tool-only mode.
            Err(_) => return,
        };
        let mut observed = false;
        loop {
            match stream.next().await {
                Some(Ok(event)) => {
                    observed = true;
                    after_event = Some(event.event_seq);
                    epoch = Some(event.epoch_id.clone());
                    if let Some(frame) = notification_frame(&event) {
                        // Never backpressure the Hub stream or the tool loop on stdout.
                        if tx.try_send(frame).is_err() && tx.is_closed() {
                            return;
                        }
                    }
                }
                Some(Err(error)) if error.is_retryable() => break,
                Some(Err(_)) => return,
                None => break,
            }
        }
        if observed {
            backoff.reset();
        }
        tokio::time::sleep(backoff.take()).await;
    }
}

/// Convert one Hub stream event into a standard MCP `notifications/message` frame.
fn notification_frame(event: &HubStreamEvent) -> Option<Value> {
    let data = if event.kind == EVENT_RESYNC_REQUIRED {
        let mut data = json!({
            "eventId": Value::Null,
            "name": EVENT_RESYNC_REQUIRED,
            "timestamp": format_rfc3339_utc(event.created_at_ms),
            "data": event.payload,
            "resyncRequired": true,
        });
        if let Some(event_id) = event.payload.get("eventId") {
            data["eventId"] = event_id.clone();
        }
        data
    } else {
        EventName::parse(&event.kind)?;
        let payload = &event.payload;
        json!({
            "eventId": payload.get("eventId").cloned().unwrap_or(Value::Null),
            "name": payload
                .get("name")
                .cloned()
                .unwrap_or_else(|| json!(event.kind)),
            "timestamp": payload
                .get("timestamp")
                .cloned()
                .unwrap_or_else(|| json!(format_rfc3339_utc(event.created_at_ms))),
            "data": payload.get("data").cloned().unwrap_or(Value::Null),
        })
    };
    Some(json!({
        "jsonrpc": "2.0",
        "method": "notifications/message",
        "params": {
            "level": "info",
            "logger": "myrlet",
            "data": data,
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream_event(kind: &str, payload: Value, seq: u64) -> HubStreamEvent {
        HubStreamEvent {
            kind: kind.to_owned(),
            created_at_ms: 1_797_843_350_303,
            payload,
            event_seq: seq,
            epoch_id: "epoch-1".to_owned(),
        }
    }

    #[test]
    fn catalog_event_becomes_standard_notification_message() {
        let event = stream_event(
            "task.failed",
            json!({
                "eventId": "evt_1",
                "name": "task.failed",
                "timestamp": "2026-12-21T08:55:50Z",
                "data": { "space_id": "general", "task_id": "ABCDEFGHJKMNPQRS" },
                "cursor": null
            }),
            1,
        );
        let frame = notification_frame(&event).unwrap();
        assert_eq!(frame["jsonrpc"], "2.0");
        assert_eq!(frame["method"], "notifications/message");
        assert_eq!(frame["params"]["level"], "info");
        assert_eq!(frame["params"]["logger"], "myrlet");
        assert_eq!(frame["params"]["data"]["eventId"], "evt_1");
        assert_eq!(frame["params"]["data"]["name"], "task.failed");
        assert_eq!(frame["params"]["data"]["timestamp"], "2026-12-21T08:55:50Z");
        assert_eq!(
            frame["params"]["data"]["data"]["task_id"],
            "ABCDEFGHJKMNPQRS"
        );
        assert!(frame["params"]["data"].get("resyncRequired").is_none());
    }

    #[test]
    fn only_the_six_catalog_event_names_are_forwarded() {
        for name in EventName::ALL {
            let event = stream_event(
                name.as_str(),
                json!({
                    "eventId": "evt_1",
                    "name": name.as_str(),
                    "timestamp": "2026-12-21T08:55:50Z",
                    "data": {}
                }),
                1,
            );
            assert!(notification_frame(&event).is_some(), "{name:?}");
        }
        for kind in ["task.updated", "inbox.changed", "task.lifecycle"] {
            let event = stream_event(kind, json!({}), 1);
            assert!(notification_frame(&event).is_none(), "{kind}");
        }
    }

    #[test]
    fn resync_marks_the_notification_and_preserves_the_hub_payload() {
        let event = stream_event(
            EVENT_RESYNC_REQUIRED,
            json!({"resyncRequired": true, "reason": "evicted", "currentEventSeq": 9}),
            9,
        );
        let frame = notification_frame(&event).unwrap();
        assert_eq!(frame["params"]["data"]["name"], "resyncRequired");
        assert_eq!(frame["params"]["data"]["resyncRequired"], true);
        assert_eq!(frame["params"]["data"]["data"]["reason"], "evicted");
        assert_eq!(
            frame["params"]["data"]["timestamp"],
            format_rfc3339_utc(event.created_at_ms)
        );
    }
}
