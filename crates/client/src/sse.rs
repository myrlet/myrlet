//! Bounded incremental Server-Sent Events parsing for the Hub event stream.

use myrlet_protocol::HubEventEnvelope;

use crate::error::ClientError;

/// Hard cap on buffered unterminated SSE bytes and on one frame's `data` payload.
pub const MAX_FRAME_BYTES: usize = 2 * 1024 * 1024;

/// One complete SSE event as received on the wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseFrame {
    pub id: Option<String>,
    pub event: Option<String>,
    pub data: String,
}

/// Incremental parser that holds partial lines until the next chunk arrives.
#[derive(Debug, Default)]
pub struct SseParser {
    pending: Vec<u8>,
    last_id: Option<String>,
    event: Option<String>,
    data: String,
    has_data: bool,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Collect the complete frames in this transport chunk.
    pub fn feed(&mut self, chunk: &[u8]) -> Result<Vec<SseFrame>, ClientError> {
        self.frames(chunk).collect()
    }

    /// The native reader awaits channel capacity between frames from the same chunk.
    pub(crate) fn frames<'a>(
        &'a mut self,
        chunk: &'a [u8],
    ) -> impl Iterator<Item = Result<SseFrame, ClientError>> + 'a {
        chunk
            .split_inclusive(|&byte| byte == b'\n')
            .filter_map(move |part| self.fragment(part).transpose())
    }

    fn fragment(&mut self, part: &[u8]) -> Result<Option<SseFrame>, ClientError> {
        let complete = part.strip_suffix(b"\n");
        let bytes = complete.unwrap_or(part);
        if self.pending.len().saturating_add(bytes.len()) > MAX_FRAME_BYTES {
            return Err(ClientError::StreamOverflow);
        }
        if complete.is_none() {
            self.pending.extend_from_slice(bytes);
            return Ok(None);
        }
        // Borrow complete lines directly. Only lines split across reads need a buffer.
        if self.pending.is_empty() {
            return self.consume_line(bytes.strip_suffix(b"\r").unwrap_or(bytes));
        }
        let mut line = std::mem::take(&mut self.pending);
        line.extend_from_slice(bytes);
        self.consume_line(line.strip_suffix(b"\r").unwrap_or(&line))
    }

    fn consume_line(&mut self, line: &[u8]) -> Result<Option<SseFrame>, ClientError> {
        if line.is_empty() {
            return Ok(self.dispatch());
        }
        if line[0] == b':' {
            return Ok(None);
        }
        let line = std::str::from_utf8(line)
            .map_err(|_| ClientError::Decode("SSE line is not valid UTF-8".to_string()))?;
        let (field, value) = match line.find(':') {
            Some(index) => {
                let value = &line[index + 1..];
                (&line[..index], value.strip_prefix(' ').unwrap_or(value))
            }
            None => (line, ""),
        };
        match field {
            "data" => {
                let length = self.data.len() + usize::from(self.has_data) + value.len();
                if length > MAX_FRAME_BYTES {
                    return Err(ClientError::StreamOverflow);
                }
                if self.has_data {
                    self.data.push('\n');
                }
                self.data.push_str(value);
                self.has_data = true;
            }
            "event" => self.event = Some(value.to_string()),
            "id" => self.last_id = Some(value.to_string()).filter(|id| !id.is_empty()),
            _ => {}
        }
        Ok(None)
    }

    fn dispatch(&mut self) -> Option<SseFrame> {
        let event = self.event.take();
        if !self.has_data {
            return None;
        }
        self.has_data = false;
        Some(SseFrame {
            id: self.last_id.clone(),
            event,
            data: std::mem::take(&mut self.data),
        })
    }
}

/// Decode a frame's `data` payload directly into a canonical Hub event, if it carries one.
pub fn decode_hub_event(frame: &SseFrame) -> Result<Option<HubEventEnvelope>, ClientError> {
    if frame.data.trim().is_empty() {
        return Ok(None);
    }
    serde_json::from_str::<HubEventEnvelope>(&frame.data)
        .map(Some)
        .map_err(|error| ClientError::Decode(format!("invalid Hub event: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_cross_arbitrary_chunk_boundaries() {
        let mut parser = SseParser::new();
        let wire = "id: 7\nevent: task.status_changed\ndata: {\"a\":1}\ndata: {\"b\":2}\n\n";
        let mut frames = Vec::new();
        for chunk in wire.as_bytes().chunks(3) {
            for frame in parser.frames(chunk) {
                frames.push(frame.unwrap());
            }
        }
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].id.as_deref(), Some("7"));
        assert_eq!(frames[0].event.as_deref(), Some("task.status_changed"));
        assert_eq!(frames[0].data, "{\"a\":1}\n{\"b\":2}");
    }

    #[test]
    fn many_frames_in_one_chunk_are_streamed() {
        let mut parser = SseParser::new();
        let mut chunk = String::new();
        for seq in 0..300u64 {
            chunk.push_str(&format!("data: {{\"seq\":{seq}}}\n\n"));
        }
        let frames = parser
            .frames(chunk.as_bytes())
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(frames.len(), 300);
        assert_eq!(frames[299].data, "{\"seq\":299}");
    }

    #[test]
    fn an_unterminated_frame_is_bounded() {
        let mut parser = SseParser::new();
        let chunk = vec![b'x'; MAX_FRAME_BYTES + 1];
        let items: Vec<_> = parser.frames(&chunk).collect();
        assert!(matches!(
            items.as_slice(),
            [Err(ClientError::StreamOverflow)]
        ));
    }

    #[test]
    fn a_terminated_frame_larger_than_the_cap_is_rejected() {
        let mut parser = SseParser::new();
        let mut chunk = b"data: ".to_vec();
        chunk.extend(std::iter::repeat_n(b'a', MAX_FRAME_BYTES));
        chunk.extend_from_slice(b"\n\n");
        let items: Vec<_> = parser.frames(&chunk).collect();
        assert!(matches!(
            items.as_slice(),
            [Err(ClientError::StreamOverflow)]
        ));
    }

    #[test]
    fn an_unterminated_data_field_is_bounded_across_chunks() {
        let mut parser = SseParser::new();
        let mut first = b"data: ".to_vec();
        first.extend(std::iter::repeat_n(b'a', MAX_FRAME_BYTES - 64));
        first.push(b'\n');
        assert!(parser.frames(&first).next().is_none());
        // The frame still has no terminating blank line; another data line pushes it over.
        let mut second = b"data: ".to_vec();
        second.extend(std::iter::repeat_n(b'b', 128));
        second.push(b'\n');
        let items: Vec<_> = parser.frames(&second).collect();
        assert!(matches!(
            items.as_slice(),
            [Err(ClientError::StreamOverflow)]
        ));
    }
}
