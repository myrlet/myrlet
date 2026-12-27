use protocol::TaskId;
use tokio::io::AsyncWriteExt;

use super::{invalid_id, Client};
use crate::error::ClientError;
use crate::transport;

impl Client {
    /// Stream one confirmed Artifact's exact bytes
    /// (`GET /v1/tasks/{id}/deliverable/artifacts/{artifactId}`).
    ///
    /// The caller reads the confirmed metadata and full-Task visibility before calling;
    /// the Hub still enforces the same read authorization. The response is written as it
    /// arrives, so a caller can verify and publish a complete file without buffering the
    /// whole Artifact in memory.
    pub async fn download_artifact<W>(
        &self,
        id: &TaskId,
        artifact_id: &str,
        writer: &mut W,
    ) -> Result<u64, ClientError>
    where
        W: tokio::io::AsyncWrite + Unpin,
    {
        self.download_artifact_with_timeout(id, artifact_id, writer, transport::REQUEST_TIMEOUT)
            .await
    }

    async fn download_artifact_with_timeout<W>(
        &self,
        id: &TaskId,
        artifact_id: &str,
        writer: &mut W,
        timeout: std::time::Duration,
    ) -> Result<u64, ClientError>
    where
        W: tokio::io::AsyncWrite + Unpin,
    {
        if !protocol::is_deliverable_id(artifact_id) {
            return Err(invalid_id());
        }
        let url = format!(
            "{}/v1/tasks/{id}/deliverable/artifacts/{artifact_id}",
            self.base_url
        );
        let request = self.http.get(&url).bearer_auth(&self.bearer);
        let mut response = http_transport::send_with_header_timeout(request, timeout)
            .await
            .map_err(transport::map_error)?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(transport::http_error(response).await);
        }
        let mut written = 0u64;
        while let Some(chunk) = http_transport::next_chunk(&mut response, timeout)
            .await
            .map_err(transport::map_error)?
        {
            if written + chunk.len() as u64 > protocol::MAX_ARTIFACT_BYTES {
                return Err(ClientError::Decode(
                    "Artifact download exceeds the maximum Artifact size".to_string(),
                ));
            }
            writer
                .write_all(&chunk)
                .await
                .map_err(|error| ClientError::Write(error.to_string()))?;
            written += chunk.len() as u64;
        }
        writer
            .flush()
            .await
            .map_err(|error| ClientError::Write(error.to_string()))?;
        Ok(written)
    }
}

#[cfg(test)]
mod tests;
