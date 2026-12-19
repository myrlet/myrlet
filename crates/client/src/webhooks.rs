//! Admin outbound webhook operations directly over the native client.

use protocol::{is_webhook_id, WebhookDeliveryListResponse, WebhookTestResponse};

use crate::error::ClientError;
use crate::ops::{decode_direct, invalid_id, Client};

impl Client {
    /// Send one explicit `webhook.test` event to a configured webhook
    /// (`POST /v1/webhooks/{id}/test`).
    pub async fn test_webhook(&self, webhook_id: &str) -> Result<WebhookTestResponse, ClientError> {
        if !is_webhook_id(webhook_id) {
            return Err(invalid_id());
        }
        let path = format!("/v1/webhooks/{webhook_id}/test");
        decode_direct(
            &self
                .exchange(reqwest::Method::POST, &path, true, None, None)
                .await?,
        )
    }

    /// Read the bounded in-memory recent webhook delivery receipts
    /// (`GET /v1/webhook-deliveries`).
    pub async fn list_webhook_deliveries(
        &self,
    ) -> Result<WebhookDeliveryListResponse, ClientError> {
        decode_direct(&self.get("/v1/webhook-deliveries").await?)
    }
}
