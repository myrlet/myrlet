//! LF framing shared by the shim's ready pipe and its one-shot socket calls.

use std::io;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};

use super::ShimResponse;

// Replies contain only status, an execution reference or a diagnostic. Requests can
// wrap a native command, including native IDs and a second layer of JSON escaping.
const RESPONSE_LIMIT: u64 = 64 * 1024;
pub(super) const REQUEST_LIMIT: u64 = 4 * crate::harness::follow::MAX_RECORD_BYTES as u64;

pub(crate) async fn read_response(reader: impl AsyncRead + Unpin) -> io::Result<ShimResponse> {
    let line = read_line(reader, RESPONSE_LIMIT).await?;
    serde_json::from_slice(&line).map_err(io::Error::other)
}

pub(super) async fn read_line(reader: impl AsyncRead + Unpin, limit: u64) -> io::Result<Vec<u8>> {
    // A deadline alone does not bound allocations from a continuously writing peer.
    let mut line = Vec::new();
    BufReader::new(reader.take(limit))
        .read_until(b'\n', &mut line)
        .await?;
    if line.last() != Some(&b'\n') {
        let kind = if line.len() as u64 == limit {
            io::ErrorKind::InvalidData
        } else {
            io::ErrorKind::UnexpectedEof
        };
        return Err(io::Error::new(kind, "oversized or incomplete shim frame"));
    }
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn shim_frame_limit_counts_lf_and_distinguishes_eof() {
        assert_eq!(read_line(&b"{}\n"[..], 3).await.unwrap(), b"{}\n");

        let incomplete = read_line(&b"{}"[..], 3).await.unwrap_err();
        assert_eq!(incomplete.kind(), io::ErrorKind::UnexpectedEof);

        let over_limit = read_line(&b"{} \n"[..], 3).await.unwrap_err();
        assert_eq!(over_limit.kind(), io::ErrorKind::InvalidData);

        let (mut writer, reader) = tokio::io::duplex(8);
        use tokio::io::AsyncWriteExt;
        writer.write_all(b"{} ").await.unwrap();
        let error = tokio::time::timeout(std::time::Duration::from_secs(1), read_line(reader, 3))
            .await
            .expect("must stop at the cap even with the writer open")
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn response_frame_is_bounded_at_its_wire_limit() {
        const BODY: &[u8] = br#"{"ok":true}"#;

        let mut exact = vec![b' '; RESPONSE_LIMIT as usize - BODY.len() - 1];
        exact.extend_from_slice(BODY);
        exact.push(b'\n');
        assert_eq!(exact.len() as u64, RESPONSE_LIMIT);
        assert!(read_response(exact.as_slice()).await.unwrap().ok);

        let mut oversized = vec![b' '; RESPONSE_LIMIT as usize - BODY.len()];
        oversized.extend_from_slice(BODY);
        oversized.push(b'\n');
        let error = read_response(oversized.as_slice()).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}
