//! Admin outbound webhook and dynamic MCP Events subscription operations over the native
//! client.

use protocol::{
    is_event_subscription_id, is_webhook_id, CreateWebhookRequest, DeleteEventSubscriptionResponse,
    DeleteWebhookResponse, EventSubscriptionListResponse, UpdateWebhookRequest,
    WebhookDeliveryListResponse, WebhookListResponse, WebhookRecord, WebhookTestResponse,
};

use crate::error::ClientError;
use crate::ops::{decode_direct, invalid_id, Client};
use crate::wire::encode_json;

impl Client {
    /// Merged static and dynamic outbound webhooks (`GET /v1/webhooks`).
    pub async fn list_webhooks(&self) -> Result<WebhookListResponse, ClientError> {
        decode_direct(&self.get("/v1/webhooks").await?)
    }

    /// One static or dynamic outbound webhook (`GET /v1/webhooks/{id}`).
    pub async fn get_webhook(&self, webhook_id: &str) -> Result<WebhookRecord, ClientError> {
        if !is_webhook_id(webhook_id) {
            return Err(invalid_id());
        }
        decode_direct(&self.get(&format!("/v1/webhooks/{webhook_id}")).await?)
    }

    /// Create one dynamic SQLite webhook (`POST /v1/webhooks`).
    pub async fn create_webhook(
        &self,
        request: &CreateWebhookRequest,
    ) -> Result<WebhookRecord, ClientError> {
        if !is_webhook_id(&request.id) {
            return Err(invalid_id());
        }
        decode_direct(
            &self
                .exchange(
                    reqwest::Method::POST,
                    "/v1/webhooks",
                    true,
                    None,
                    Some(encode_json(request)),
                )
                .await?,
        )
    }

    /// Update one dynamic SQLite webhook (`PATCH /v1/webhooks/{id}`).
    pub async fn update_webhook(
        &self,
        webhook_id: &str,
        request: &UpdateWebhookRequest,
    ) -> Result<WebhookRecord, ClientError> {
        if !is_webhook_id(webhook_id) {
            return Err(invalid_id());
        }
        let path = format!("/v1/webhooks/{webhook_id}");
        decode_direct(
            &self
                .exchange(
                    reqwest::Method::PATCH,
                    &path,
                    true,
                    None,
                    Some(encode_json(request)),
                )
                .await?,
        )
    }

    /// Delete one dynamic SQLite webhook (`DELETE /v1/webhooks/{id}`).
    pub async fn delete_webhook(
        &self,
        webhook_id: &str,
    ) -> Result<DeleteWebhookResponse, ClientError> {
        if !is_webhook_id(webhook_id) {
            return Err(invalid_id());
        }
        let path = format!("/v1/webhooks/{webhook_id}");
        decode_direct(
            &self
                .exchange(reqwest::Method::DELETE, &path, true, None, None)
                .await?,
        )
    }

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

    /// Sanitized dynamic Remote MCP Events subscriptions (`GET /v1/event-subscriptions`).
    pub async fn list_event_subscriptions(
        &self,
    ) -> Result<EventSubscriptionListResponse, ClientError> {
        decode_direct(&self.get("/v1/event-subscriptions").await?)
    }

    /// Revoke one dynamic Remote MCP Events subscription
    /// (`DELETE /v1/event-subscriptions/{id}`).
    pub async fn delete_event_subscription(
        &self,
        subscription_id: &str,
    ) -> Result<DeleteEventSubscriptionResponse, ClientError> {
        if !is_event_subscription_id(subscription_id) {
            return Err(invalid_id());
        }
        let path = format!("/v1/event-subscriptions/{subscription_id}");
        decode_direct(
            &self
                .exchange(reqwest::Method::DELETE, &path, true, None, None)
                .await?,
        )
    }
}
