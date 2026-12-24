//! Raw Harness stdout archive download (`GET /v1/tasks/{id}/archive`).
//!
//! The Hub advertises the exact uncompressed byte count in `Content-Length` and its
//! SHA-256 in a quoted `ETag`. Bytes stream to the caller's writer as they arrive; the
//! caller verifies the written SHA-256 against the returned metadata before publishing.

use protocol::{ArchiveMetadata, TaskId, MAX_ARCHIVE_UNCOMPRESSED_BYTES};
use tokio::io::AsyncWriteExt;

use crate::error::ClientError;
use crate::ops::Client;
use crate::transport;

impl Client {
    /// Stream one Task's exact uncompressed Harness stdout archive
    /// (`GET /v1/tasks/{id}/archive`).
    ///
    /// The response must advertise a bounded `Content-Length` and a quoted SHA-256
    /// `ETag`; the body must match the declared length. The returned metadata carries
    /// that expected byte count and digest so the caller can verify its temporary file
    /// before publishing.
    pub async fn download_task_archive<W>(
        &self,
        id: &TaskId,
        writer: &mut W,
    ) -> Result<ArchiveMetadata, ClientError>
    where
        W: tokio::io::AsyncWrite + Unpin,
    {
        self.download_task_archive_with_timeout(id, writer, transport::REQUEST_TIMEOUT)
            .await
    }

    async fn download_task_archive_with_timeout<W>(
        &self,
        id: &TaskId,
        writer: &mut W,
        timeout: std::time::Duration,
    ) -> Result<ArchiveMetadata, ClientError>
    where
        W: tokio::io::AsyncWrite + Unpin,
    {
        let url = format!("{}/v1/tasks/{id}/archive", self.base_url);
        let request = self.http.get(&url).bearer_auth(&self.bearer);
        let mut response = http_transport::send_with_header_timeout(request, timeout)
            .await
            .map_err(transport::map_error)?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(transport::http_error(response).await);
        }
        let expected = parse_archive_headers(response.headers())?;
        let mut written = 0_u64;
        while let Some(chunk) = http_transport::next_chunk(&mut response, timeout)
            .await
            .map_err(transport::map_error)?
        {
            let next = written.saturating_add(chunk.len() as u64);
            if next > expected.raw_length {
                return Err(ClientError::Decode(
                    "Task archive download exceeds the declared Content-Length".to_string(),
                ));
            }
            writer
                .write_all(&chunk)
                .await
                .map_err(|error| ClientError::Write(error.to_string()))?;
            written = next;
        }
        if written != expected.raw_length {
            return Err(ClientError::Decode(format!(
                "Task archive download ended after {written} bytes, expected {}",
                expected.raw_length
            )));
        }
        writer
            .flush()
            .await
            .map_err(|error| ClientError::Write(error.to_string()))?;
        Ok(expected)
    }
}

/// Require the archive response's bounded `Content-Length` and quoted SHA-256 `ETag`.
fn parse_archive_headers(
    headers: &reqwest::header::HeaderMap,
) -> Result<ArchiveMetadata, ClientError> {
    let raw_length = headers
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(|| {
            ClientError::Decode("Task archive response has no valid Content-Length".to_string())
        })?;
    if raw_length > MAX_ARCHIVE_UNCOMPRESSED_BYTES {
        return Err(ClientError::Decode(format!(
            "Task archive download exceeds the maximum size of {MAX_ARCHIVE_UNCOMPRESSED_BYTES} bytes"
        )));
    }
    let raw_sha256 = headers
        .get(reqwest::header::ETAG)
        .and_then(|value| value.to_str().ok())
        .and_then(parse_quoted_sha256)
        .ok_or_else(|| {
            ClientError::Decode("Task archive response has no valid SHA-256 ETag".to_string())
        })?;
    Ok(ArchiveMetadata {
        raw_length,
        raw_sha256,
    })
}

fn parse_quoted_sha256(raw: &str) -> Option<String> {
    let inner = raw.strip_prefix('"')?.strip_suffix('"')?;
    if inner.len() != 64 || !inner.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(inner.to_ascii_lowercase())
}
