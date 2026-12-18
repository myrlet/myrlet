//! Hub outbound webhooks (`webhooks.md`): high-signal event fan-out, HMAC-SHA256 signing,
//! and bounded best-effort delivery off the Hub request path.
//!
//! Static `webhooks` entries come from `hub/hub.yaml` only. Secrets stay in memory, never
//! appear in logs, and are never exposed on any route.

pub mod config;

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Duration;

use hmac::{Hmac, Mac};
use serde::Serialize;
use serde_json::Value;
use sha2::Sha256;
use tokio::sync::{mpsc, watch, Mutex, Semaphore};
use uuid::Uuid;

pub use config::{RawWebhook, Webhook, WebhookEvent};

/// Per-attempt delivery timeout. A slow receiver never blocks the Hub or the event loop.
pub const DELIVERY_TIMEOUT_MS: u64 = 10_000;
/// Fixed delays between the initial attempt and its three retries (1 s, 5 s, 15 s).
pub const RETRY_DELAYS_MS: [u64; 3] = [1_000, 5_000, 15_000];
/// Bounded in-memory queue depth; a full queue drops the newest event with a warning.
pub const QUEUE_DEPTH: usize = 256;
/// Concurrent in-flight deliveries; over-limit events are dropped with a warning.
pub const MAX_IN_FLIGHT: usize = 8;

/// Delivery timing. Production uses the fixed constants; unit tests shrink them.
#[derive(Clone, Copy)]
pub(crate) struct Timing {
    pub(crate) timeout_ms: u64,
    pub(crate) retry_delays_ms: &'static [u64],
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            timeout_ms: DELIVERY_TIMEOUT_MS,
            retry_delays_ms: &RETRY_DELAYS_MS,
        }
    }
}

/// The one JSON body shape every delivery carries.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Body<'a> {
    event_id: &'a str,
    event: &'a str,
    created_at_ms: i64,
    data: &'a Value,
}

/// One high-signal event occurrence, shared by every subscribed webhook.
struct Occurrence {
    id: String,
    event: WebhookEvent,
    created_at_ms: i64,
    data: Value,
}

/// Outbound webhook dispatcher owned by [`crate::HubState`].
///
/// `notify` only appends to a bounded in-memory queue; the dispatched task owns retries.
pub struct Webhooks {
    webhooks: Arc<Vec<Webhook>>,
    tx: mpsc::Sender<Arc<Occurrence>>,
    rx: Mutex<Option<mpsc::Receiver<Arc<Occurrence>>>>,
    in_flight: Arc<Semaphore>,
    client: reqwest::Client,
    timing: Timing,
}

impl Webhooks {
    pub fn new(webhooks: Vec<Webhook>) -> Self {
        Self::with_timing(webhooks, Timing::default())
    }

    pub(crate) fn with_timing(webhooks: Vec<Webhook>, timing: Timing) -> Self {
        let (tx, rx) = mpsc::channel(QUEUE_DEPTH);
        // Shared transport policy: verified TLS, no environment proxies, and redirects are
        // never followed. A subscribed receiver therefore cannot bounce a signed POST to a
        // host or scheme the `hub.yaml` URL rule rejects.
        let client = http_transport::build_http_client(None, None)
            .expect("the shared HTTP transport client policy builds");
        Self {
            webhooks: Arc::new(webhooks),
            tx,
            rx: Mutex::new(Some(rx)),
            in_flight: Arc::new(Semaphore::new(MAX_IN_FLIGHT)),
            client,
            timing,
        }
    }

    /// Enqueue one event occurrence. Non-blocking: when nothing subscribes it is a cheap
    /// no-op, and when the bounded queue is full the event is logged and dropped.
    pub(crate) fn notify(&self, event: WebhookEvent, data: Value) {
        if !self
            .webhooks
            .iter()
            .any(|webhook| webhook.enabled && webhook.events.contains(&event))
        {
            return;
        }
        let occurrence = Arc::new(Occurrence {
            id: format!("evt_{}", Uuid::new_v4().simple()),
            event,
            created_at_ms: protocol::now_ms(),
            data,
        });
        if self.tx.try_send(occurrence).is_err() {
            tracing::warn!(
                event = event.as_str(),
                "outbound webhook queue is full; event dropped"
            );
        }
    }

    /// Fan queued occurrences out to subscribed webhooks until the Hub shuts down.
    pub async fn run(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        let Some(mut rx) = self.rx.lock().await.take() else {
            return;
        };
        loop {
            tokio::select! {
                biased;
                _ = shutdown.changed() => break,
                received = rx.recv() => {
                    let Some(occurrence) = received else { break };
                    self.fan_out(occurrence);
                }
            }
        }
    }

    fn fan_out(self: &Arc<Self>, occurrence: Arc<Occurrence>) {
        let Ok(body) = serde_json::to_vec(&Body {
            event_id: &occurrence.id,
            event: occurrence.event.as_str(),
            created_at_ms: occurrence.created_at_ms,
            data: &occurrence.data,
        }) else {
            return;
        };
        let body = Arc::new(body);
        for webhook in self.webhooks.iter() {
            if !webhook.enabled || !webhook.events.contains(&occurrence.event) {
                continue;
            }
            let Ok(permit) = self.in_flight.clone().try_acquire_owned() else {
                tracing::warn!(
                    webhook = %webhook.id,
                    event = occurrence.event.as_str(),
                    "outbound webhook delivery budget is full; event dropped"
                );
                continue;
            };
            let this = self.clone();
            let webhook = webhook.clone();
            let occurrence = occurrence.clone();
            let body = body.clone();
            tokio::spawn(async move {
                let _permit = permit;
                this.deliver(&webhook, &occurrence, &body).await;
            });
        }
    }

    async fn deliver(&self, webhook: &Webhook, occurrence: &Occurrence, body: &[u8]) {
        let signature = webhook
            .secret
            .as_ref()
            .map(|secret| signature_header(secret.expose(), body));
        let attempts = self.timing.retry_delays_ms.len() + 1;
        for attempt in 0..attempts {
            match self
                .attempt(webhook, occurrence, body, signature.as_deref())
                .await
            {
                Ok(()) => return,
                Err(reason) => match self.timing.retry_delays_ms.get(attempt) {
                    Some(delay) => tokio::time::sleep(Duration::from_millis(*delay)).await,
                    None => tracing::warn!(
                        webhook = %webhook.id,
                        event = occurrence.event.as_str(),
                        event_id = %occurrence.id,
                        attempts,
                        reason,
                        "outbound webhook delivery failed"
                    ),
                },
            }
        }
    }

    async fn attempt(
        &self,
        webhook: &Webhook,
        occurrence: &Occurrence,
        body: &[u8],
        signature: Option<&str>,
    ) -> Result<(), &'static str> {
        let mut request = self
            .client
            .post(&webhook.url)
            .timeout(Duration::from_millis(self.timing.timeout_ms))
            .header("Content-Type", "application/json")
            .header("X-Myrlet-Event", occurrence.event.as_str())
            .header("X-Myrlet-Event-Id", &occurrence.id)
            .body(body.to_vec());
        if let Some(signature) = signature {
            request = request.header("X-Myrlet-Signature-256", signature);
        }
        match request.send().await {
            Ok(response) if response.status().is_success() => Ok(()),
            // Redirects are never followed; a 3xx answer fails the attempt and is retried
            // against the same configured URL, never against the `Location` target.
            Ok(response) if response.status().is_redirection() => Err("redirect refused"),
            Ok(_) => Err("non-2xx response"),
            Err(error) if error.is_timeout() => Err("timed out"),
            Err(_) => Err("request failed"),
        }
    }
}

/// `X-Myrlet-Signature-256` value: `sha256=<lowercase hex>` over the exact request body.
pub fn signature_header(secret: &str, body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
        .expect("HMAC-SHA256 accepts a key of any length");
    mac.update(body);
    let digest = mac.finalize().into_bytes();
    let mut value = String::from("sha256=");
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(value, "{byte:02x}");
    }
    value
}
