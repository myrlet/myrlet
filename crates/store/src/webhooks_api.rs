//! Async `HubStore` facade for dynamic outbound webhooks.

use crate::error::StoreError;
use crate::webhooks::{
    NewWebhook, StoredWebhook, StoredWebhookCandidate, StoredWebhookWithSecrets, WebhookUpdate,
};
use crate::HubStore;

impl HubStore {
    pub async fn list_webhooks(&self) -> Result<Vec<StoredWebhook>, StoreError> {
        let keyring = self.mcp_event_keyring.clone();
        self.db
            .call(move |conn| crate::webhooks::list_webhooks(conn, &keyring))
            .await
    }

    pub async fn get_webhook(&self, id: String) -> Result<Option<StoredWebhook>, StoreError> {
        let keyring = self.mcp_event_keyring.clone();
        self.db
            .call(move |conn| crate::webhooks::get_webhook(conn, &keyring, &id))
            .await
    }

    pub async fn list_webhook_candidates(&self) -> Result<Vec<StoredWebhookCandidate>, StoreError> {
        self.db
            .call(|conn| crate::webhooks::list_webhook_candidates(conn))
            .await
    }

    pub async fn create_webhook(
        &self,
        input: NewWebhook,
        now_ms: i64,
    ) -> Result<StoredWebhook, StoreError> {
        let keyring = self.mcp_event_keyring.clone();
        self.db
            .call(move |conn| crate::webhooks::create_webhook(conn, &input, &keyring, now_ms))
            .await
    }

    pub async fn update_webhook(
        &self,
        id: String,
        update: WebhookUpdate,
        now_ms: i64,
    ) -> Result<StoredWebhook, StoreError> {
        let keyring = self.mcp_event_keyring.clone();
        self.db
            .call(move |conn| crate::webhooks::update_webhook(conn, &id, &update, &keyring, now_ms))
            .await
    }

    pub async fn delete_webhook(&self, id: String) -> Result<(), StoreError> {
        self.db
            .call(move |conn| crate::webhooks::delete_webhook(conn, &id))
            .await
    }

    pub async fn list_webhooks_with_secrets(
        &self,
        ids: Vec<String>,
    ) -> Result<Vec<StoredWebhookWithSecrets>, StoreError> {
        let keyring = self.mcp_event_keyring.clone();
        self.db
            .call(move |conn| crate::webhooks::list_webhooks_with_secrets(conn, &keyring, &ids))
            .await
    }

    pub async fn webhook_with_secrets(
        &self,
        id: String,
    ) -> Result<Option<StoredWebhookWithSecrets>, StoreError> {
        let keyring = self.mcp_event_keyring.clone();
        self.db
            .call(move |conn| crate::webhooks::get_webhook_with_secrets(conn, &id, &keyring))
            .await
    }
}
