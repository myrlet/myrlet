//! Async `HubStore` facade for durable MCP Events subscriptions and delivery state.

use protocol::{EventFilter, EventPrincipalKind, EventScope};

use crate::error::StoreError;
use crate::mcp_events::{ClaimedDelivery, DeliveryOutcome, NewSubscription, StoredSubscription};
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

    /// Revoke one caller-owned subscription and suppress its pending deliveries.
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

    /// Whether every resource named by a subscription filter is currently visible.
    pub async fn mcp_event_filter_targets_visible(
        &self,
        filter: EventFilter,
    ) -> Result<bool, StoreError> {
        self.db
            .call(move |conn| crate::mcp_events::filter_targets_visible(conn, &filter))
            .await
    }

    /// Delivery-time resource visibility recheck for one occurrence scope.
    pub async fn mcp_event_scope_visible(&self, scope: EventScope) -> Result<bool, StoreError> {
        self.db
            .call(move |conn| crate::mcp_events::scope_visible(conn, &scope))
            .await
    }

    /// Lease due pending deliveries with their exact stored body and opened signing key.
    pub async fn claim_due_mcp_event_deliveries(
        &self,
        now_ms: i64,
        limit: usize,
        lease_ms: i64,
        max_attempts: i64,
    ) -> Result<Vec<ClaimedDelivery>, StoreError> {
        let keyring = self.mcp_event_keyring.clone();
        self.db
            .call(move |conn| {
                crate::mcp_events::claim_due_deliveries(
                    conn,
                    now_ms,
                    limit,
                    lease_ms,
                    max_attempts,
                    &keyring,
                )
            })
            .await
    }

    /// Record one delivery outcome; `false` means the row was already terminal.
    pub async fn record_mcp_event_delivery_outcome(
        &self,
        subscription_id: String,
        event_id: String,
        outcome: DeliveryOutcome,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        self.db
            .call(move |conn| {
                crate::mcp_events::record_delivery_outcome(
                    conn,
                    &subscription_id,
                    &event_id,
                    &outcome,
                    now_ms,
                )
            })
            .await
    }

    /// Suppress every pending delivery of one subscription.
    pub async fn suppress_mcp_event_subscription_deliveries(
        &self,
        subscription_id: String,
        reason: String,
        now_ms: i64,
    ) -> Result<usize, StoreError> {
        self.db
            .call(move |conn| {
                crate::mcp_events::suppress_pending_deliveries(
                    conn,
                    &subscription_id,
                    &reason,
                    now_ms,
                )
            })
            .await
    }

    /// Whether one per-device Admin CLI credential still exists (not revoked).
    pub async fn admin_credential_exists(&self, credential_id: String) -> Result<bool, StoreError> {
        self.db
            .call(move |conn| crate::admin::credential_exists(conn, &credential_id))
            .await
    }
}
