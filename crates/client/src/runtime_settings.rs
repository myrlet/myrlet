//! Hub runtime-overridable settings over the native client.

use protocol::{RuntimeSettings, UpdateRuntimeSettingsRequest};

use crate::error::ClientError;
use crate::ops::{decode_direct, Client};

impl Client {
    /// Read current effective runtime settings (`GET /v1/settings/runtime`).
    pub async fn runtime_settings(&self) -> Result<RuntimeSettings, ClientError> {
        decode_direct(&self.get("/v1/settings/runtime").await?)
    }

    /// Update runtime settings and return the effective values (`PATCH /v1/settings/runtime`).
    pub async fn update_runtime_settings(
        &self,
        request: &UpdateRuntimeSettingsRequest,
    ) -> Result<RuntimeSettings, ClientError> {
        self.write_json(
            reqwest::Method::PATCH,
            "/v1/settings/runtime",
            None,
            request,
        )
        .await
    }
}
