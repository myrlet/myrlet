//! Native SSE stream: a bounded channel of decoded Hub events fed by `reqwest` chunks.

use protocol::HubStreamEvent;
use tokio::sync::mpsc;

use crate::error::ClientError;
use crate::sse::{decode_hub_stream_event, SseParser};

/// Bounded capacity of the decode-to-consumer SSE channel.
const EVENT_CHANNEL_CAPACITY: usize = 256;

/// Bounded receiver of decoded Hub events from one open SSE stream.
pub struct EventStream {
    rx: mpsc::Receiver<Result<HubStreamEvent, ClientError>>,
}

impl EventStream {
    /// Await the next event; `None` once the Hub closes the stream.
    pub async fn next(&mut self) -> Option<Result<HubStreamEvent, ClientError>> {
        self.rx.recv().await
    }
}

/// Start pumping `response` into a bounded [`EventStream`] on the current runtime.
pub fn connect(mut response: reqwest::Response) -> EventStream {
    let (tx, rx) = mpsc::channel(EVENT_CHANNEL_CAPACITY);
    tokio::spawn(async move {
        let mut parser = SseParser::default();
        loop {
            let chunk = tokio::select! {
                _ = tx.closed() => return,
                next = response.chunk() => match next {
                    Ok(Some(chunk)) => chunk,
                    Ok(None) => return,
                    Err(error) => {
                        let _ = tx
                            .send(Err(ClientError::Transport(http_transport::transport_message(error))))
                            .await;
                        return;
                    }
                }
            };
            let frames = parser.frames(&chunk);
            for frame in frames {
                let frame = match frame {
                    Ok(frame) => frame,
                    Err(error) => {
                        let _ = tx.send(Err(error)).await;
                        return;
                    }
                };
                match decode_hub_stream_event(&frame) {
                    Ok(Some(event)) => {
                        if tx.send(Ok(event)).await.is_err() {
                            return;
                        }
                    }
                    Ok(None) => {}
                    Err(error) => {
                        let _ = tx.send(Err(error)).await;
                        return;
                    }
                }
            }
        }
    });
    EventStream { rx }
}
