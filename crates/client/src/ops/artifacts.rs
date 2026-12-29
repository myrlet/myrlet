use protocol::TaskId;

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
        let response =
            transport::open_streaming_get(&self.http, &url, &self.bearer, None, timeout).await?;
        transport::copy_body(
            response,
            writer,
            timeout,
            protocol::MAX_ARTIFACT_BYTES,
            "Artifact download exceeds the maximum Artifact size",
        )
        .await
    }
}

#[cfg(test)]
mod tests;
