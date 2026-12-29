//! Async `HubStore` facade for durable MCP Events subscriptions and delivery state.

use protocol::{EventFilter, EventName, EventPrincipalKind};

use crate::error::StoreError;
use crate::mcp_events::{NewSubscription, StoredSubscription};
use crate::HubStore;

impl HubStore {
    /// Load one subscription's non-secret state.
    pub async fn mcp_event_subscription(
        &self,
        id: String,
    ) -> Result<Option<StoredSubscription>, StoreError> {
        self.db
            .call(move |conn| crate::mcp_events::load_subscription(conn, &id))
            .await
    }

    /// Create, refresh, or reactivate one deterministic subscription with its sealed key.
    pub async fn put_mcp_event_subscription(
        &self,
        input: NewSubscription,
        now_ms: i64,
    ) -> Result<StoredSubscription, StoreError> {
        let keyring = self.mcp_event_keyring.clone();
        self.db
            .call(move |conn| {
                crate::mcp_events::upsert_subscription(conn, &input, &keyring, now_ms)
            })
            .await
    }

    /// Check the fixed active subscription caps before a callback challenge.
    pub async fn check_mcp_event_subscription_capacity(
        &self,
        principal_kind: EventPrincipalKind,
        principal_id: String,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.db
            .call(move |conn| {
                crate::mcp_events::ensure_subscription_capacity(
                    conn,
                    principal_kind,
                    &principal_id,
                    now_ms,
                )
            })
            .await
    }

    /// Whether an active subscription already holds the exact presented signing key.
    pub async fn mcp_event_subscription_secret_matches(
        &self,
        id: String,
        signing_key: protocol::WebhookSigningKey,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        let keyring = self.mcp_event_keyring.clone();
        self.db
            .call(move |conn| {
                crate::mcp_events::subscription_secret_matches(
                    conn,
                    &id,
                    &signing_key,
                    &keyring,
                    now_ms,
                )
            })
            .await
    }

    /// Revoke one caller-owned subscription.
    pub async fn revoke_mcp_event_subscription(
        &self,
        principal_kind: EventPrincipalKind,
        principal_id: String,
        id: String,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        self.db
            .call(move |conn| {
                crate::mcp_events::revoke_subscription(
                    conn,
                    principal_kind,
                    &principal_id,
                    &id,
                    now_ms,
                )
            })
            .await
    }

    /// List every dynamic subscription, including revoked and expired rows.
    pub async fn list_mcp_event_subscriptions(
        &self,
    ) -> Result<Vec<StoredSubscription>, StoreError> {
        self.db
            .call(|conn| crate::mcp_events::list_subscriptions(conn))
            .await
    }

    /// Admin revocation by deterministic subscription id.
    pub async fn admin_revoke_mcp_event_subscription(
        &self,
        id: String,
        now_ms: i64,
    ) -> Result<Option<bool>, StoreError> {
        self.db
            .call(move |conn| crate::mcp_events::revoke_subscription_by_id(conn, &id, now_ms))
            .await
    }

    /// Whether every resource named by a subscription filter is currently visible.
    pub async fn mcp_event_filter_targets_visible(
        &self,
        filter: EventFilter,
    ) -> Result<bool, StoreError> {
        self.db
            .call(move |conn| crate::mcp_events::filter_targets_visible(conn, &filter))
            .await
    }

    /// Load every active subscription registered for one event name.
    pub async fn mcp_event_subscriptions_for_event(
        &self,
        event_name: EventName,
        now_ms: i64,
    ) -> Result<Vec<StoredSubscription>, StoreError> {
        self.db
            .call(move |conn| {
                crate::mcp_events::load_subscriptions_for_event(conn, event_name, now_ms)
            })
            .await
    }

    /// Load one subscription and its opened signing key, when decryptable.
    pub async fn mcp_event_subscription_with_key(
        &self,
        id: String,
    ) -> Result<Option<(StoredSubscription, Option<protocol::WebhookSigningKey>)>, StoreError> {
        let keyring = self.mcp_event_keyring.clone();
        self.db
            .call(move |conn| crate::mcp_events::load_subscription_with_key(conn, &id, &keyring))
            .await
    }

    /// Whether one per-device Admin CLI credential still exists (not revoked).
    pub async fn admin_credential_exists(&self, credential_id: String) -> Result<bool, StoreError> {
        self.db
            .call(move |conn| crate::admin::credential_exists(conn, &credential_id))
            .await
    }
}
