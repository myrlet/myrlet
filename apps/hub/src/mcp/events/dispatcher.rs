//! Background MCP Events delivery dispatcher: startup/periodic scans, leases, retries,
//! principal and visibility rechecks, and exact-body signed delivery.

use std::sync::Arc;

use futures::StreamExt;
use protocol::EventPrincipalKind;
use store::{ClaimedDelivery, DeliveryOutcome, StoredSubscription};
use tokio::sync::watch;

use super::callback::{CallbackError, SignedCallbackHeaders};
use super::verification::signing_timestamp_secs;
use super::McpEvents;
use crate::state::HubState;

impl McpEvents {
    /// Spawn the single background delivery loop for one Hub state.
    pub(crate) fn spawn_loop(state: &HubState) -> tokio::task::JoinHandle<()> {
        let events = state.mcp_events.clone();
        let shutdown = state.shutdown_signal();
        let task_state = state.clone();
        tokio::spawn(async move {
            events.run(task_state, shutdown).await;
        })
    }

    async fn run(self: Arc<Self>, state: HubState, mut shutdown: watch::Receiver<bool>) {
        let mut interval = tokio::time::interval(self.timing.poll_interval);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                biased;
                _ = shutdown.changed() => break,
                _ = interval.tick() => {
                    if let Err(error) = self.tick(&state).await {
                        tracing::warn!(%error, "MCP Events delivery scan failed");
                    }
                }
            }
        }
    }

    /// Lease and process one batch of due deliveries. Also used directly by unit tests.
    pub(crate) async fn tick(&self, state: &HubState) -> Result<(), store::StoreError> {
        let max_attempts = i64::try_from(self.timing.retry_delays_ms.len()).unwrap_or(3) + 1;
        let claimed = state
            .store
            .claim_due_mcp_event_deliveries(
                protocol::now_ms(),
                self.timing.batch_limit,
                self.timing.lease_ms,
                max_attempts,
            )
            .await?;
        futures::stream::iter(claimed)
            .for_each_concurrent(super::EVENT_MAX_IN_FLIGHT, |delivery| async move {
                if let Err(error) = self.deliver(state, delivery).await {
                    tracing::warn!(%error, "MCP Events delivery outcome could not be recorded");
                }
            })
            .await;
        Ok(())
    }

    async fn deliver(
        &self,
        state: &HubState,
        claimed: ClaimedDelivery,
    ) -> Result<(), store::StoreError> {
        let check_ms = protocol::now_ms();
        let Some(subscription) = state
            .store
            .mcp_event_subscription(claimed.subscription_id.clone())
            .await?
        else {
            return self
                .record(
                    state,
                    claimed,
                    DeliveryOutcome::Suppressed {
                        reason: "subscription_missing".to_owned(),
                    },
                )
                .await;
        };
        if subscription.revoked_at_ms.is_some() {
            return suppress_subscription(
                state,
                &subscription.id,
                "subscription_revoked",
                check_ms,
            )
            .await;
        }
        if subscription.expires_at_ms <= check_ms {
            return suppress_subscription(
                state,
                &subscription.id,
                "subscription_expired",
                check_ms,
            )
            .await;
        }
        if subscription.secret_version != claimed.subscription.secret_version
            || subscription.callback_url != claimed.subscription.callback_url
            || subscription.event_name != claimed.subscription.event_name
        {
            return self
                .record(
                    state,
                    claimed,
                    DeliveryOutcome::Retry {
                        next_attempt_at_ms: protocol::now_ms(),
                    },
                )
                .await;
        }
        if !self.principal_authorized(state, &subscription).await? {
            return suppress_subscription(
                state,
                &subscription.id,
                "principal_unauthorized",
                check_ms,
            )
            .await;
        }
        let (event_name, scope) = match protocol::event_scope_from_webhook_body(&claimed.body) {
            Ok(parsed) => parsed,
            Err(_) => {
                return self
                    .record(
                        state,
                        claimed,
                        DeliveryOutcome::Failed {
                            reason: "invalid_body".to_owned(),
                        },
                    )
                    .await;
            }
        };
        if event_name != subscription.event_name || !subscription.filter.matches_scope(&scope) {
            return self
                .record(
                    state,
                    claimed,
                    DeliveryOutcome::Suppressed {
                        reason: "filter_mismatch".to_owned(),
                    },
                )
                .await;
        }
        if !state.store.mcp_event_scope_visible(scope).await? {
            return self
                .record(
                    state,
                    claimed,
                    DeliveryOutcome::Suppressed {
                        reason: "target_not_visible".to_owned(),
                    },
                )
                .await;
        }
        let Some(signing_key) = claimed.signing_key.as_ref() else {
            return self
                .record(
                    state,
                    claimed,
                    DeliveryOutcome::Failed {
                        reason: "signing_key_unavailable".to_owned(),
                    },
                )
                .await;
        };
        let timestamp_secs = signing_timestamp_secs();
        let headers = SignedCallbackHeaders {
            webhook_id: claimed.event_id.clone(),
            webhook_timestamp: timestamp_secs.to_string(),
            webhook_signature: signing_key.signature_header(
                &claimed.event_id,
                timestamp_secs,
                &claimed.body,
            ),
            subscription_id: claimed.subscription_id.clone(),
        };
        let outcome = match self
            .callback
            .post(
                &subscription.callback_url,
                &headers,
                &claimed.body,
                false,
                self.timing.attempt_timeout,
            )
            .await
        {
            Ok(response) => self.classify_status(response.status, &claimed),
            Err(error) => self.classify_error(error, &claimed),
        };
        self.record(state, claimed, outcome).await
    }

    async fn principal_authorized(
        &self,
        state: &HubState,
        subscription: &StoredSubscription,
    ) -> Result<bool, store::StoreError> {
        if !state.config.mcp.enabled {
            return Ok(false);
        }
        match subscription.principal_kind {
            EventPrincipalKind::Admin => {
                if !state.config.mcp.allow_admin_token {
                    return Ok(false);
                }
                state
                    .store
                    .admin_credential_exists(subscription.principal_id.clone())
                    .await
            }
            EventPrincipalKind::OAuth => Ok(state
                .config
                .mcp
                .oauth
                .as_ref()
                .is_some_and(|oauth| oauth.allows_principal(&subscription.principal_id))),
        }
    }

    pub(super) fn classify_status(
        &self,
        status: u16,
        claimed: &ClaimedDelivery,
    ) -> DeliveryOutcome {
        if (200..300).contains(&status) {
            DeliveryOutcome::Delivered
        } else if matches!(status, 408 | 425 | 429 | 500..=599) {
            self.transient(claimed, format!("http_{status}"))
        } else {
            DeliveryOutcome::Failed {
                reason: format!("http_{status}"),
            }
        }
    }

    pub(super) fn classify_error(
        &self,
        error: CallbackError,
        claimed: &ClaimedDelivery,
    ) -> DeliveryOutcome {
        match error {
            CallbackError::Timeout | CallbackError::Dns | CallbackError::Transport => {
                self.transient(claimed, error.reason().to_owned())
            }
            other => DeliveryOutcome::Failed {
                reason: other.reason().to_owned(),
            },
        }
    }

    fn transient(&self, claimed: &ClaimedDelivery, reason: String) -> DeliveryOutcome {
        let index = usize::try_from(claimed.attempts.saturating_sub(1)).unwrap_or(usize::MAX);
        match self.timing.retry_delays_ms.get(index) {
            Some(delay_ms) => DeliveryOutcome::Retry {
                next_attempt_at_ms: protocol::now_ms()
                    .saturating_add(i64::try_from(*delay_ms).unwrap_or(i64::MAX)),
            },
            None => DeliveryOutcome::Failed { reason },
        }
    }

    async fn record(
        &self,
        state: &HubState,
        claimed: ClaimedDelivery,
        outcome: DeliveryOutcome,
    ) -> Result<(), store::StoreError> {
        state
            .store
            .record_mcp_event_delivery_outcome(
                claimed.subscription_id,
                claimed.event_id,
                outcome,
                protocol::now_ms(),
            )
            .await
            .map(|_| ())
    }
}

async fn suppress_subscription(
    state: &HubState,
    subscription_id: &str,
    reason: &str,
    now_ms: i64,
) -> Result<(), store::StoreError> {
    state
        .store
        .suppress_mcp_event_subscription_deliveries(
            subscription_id.to_owned(),
            reason.to_owned(),
            now_ms,
        )
        .await
        .map(|_| ())
}
