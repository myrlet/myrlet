//! Event publication and runtime settings resolved from the store.

use super::*;

impl HubState {
    /// Startup defaults for runtime-overridable settings, resolved from `hub.yaml`.
    pub fn runtime_defaults(&self) -> RuntimeSettingsDefaults {
        self.config.runtime_defaults()
    }

    /// Current effective runtime settings, resolving stored overrides over startup defaults.
    pub async fn runtime_settings(&self) -> Result<RuntimeSettings, store::StoreError> {
        self.store
            .load_runtime_settings(self.runtime_defaults())
            .await
    }

    pub fn publish_event(&self, event: Option<HubEventEnvelope>) {
        self.publish_events(event);
    }
    pub fn publish_events(&self, events: impl IntoIterator<Item = HubEventEnvelope>) {
        for event in events {
            self.note_queue_order_change(&event);
            self.events.publish(event);
        }
    }

    /// The one post-commit notification outlet: publish the unified notification event to
    /// the shared broadcaster for SSE/live consumers and enqueue it on the unified Standard
    /// Webhooks dispatcher.
    pub(crate) fn notify(&self, occurrence: EventOccurrence) {
        let body = EventWebhookBody::from_occurrence(&occurrence);
        let payload = serde_json::to_value(&body).unwrap_or(serde_json::Value::Null);
        self.events.publish(HubEventEnvelope {
            kind: body.name.as_str().to_owned(),
            created_at_ms: occurrence.occurred_at_ms,
            payload,
        });
        self.webhooks.notify(occurrence);
    }

    /// A created, queued, or edited Task may have entered the claim order or moved within it.
    /// The wakeup loop records its ID and rewinds its scan cursor if the Task now sorts at or
    /// before that cursor, so a new or reprioritized higher-priority Task is not delayed
    /// behind the rest of the sweep.
    fn note_queue_order_change(&self, event: &HubEventEnvelope) {
        if !matches!(
            event.kind.as_str(),
            store::tasks::EVENT_TASK_CREATED
                | store::tasks::EVENT_TASK_QUEUED
                | store::tasks::EVENT_TASK_UPDATED
        ) {
            return;
        }
        let Some(task_id) = event
            .payload
            .get("taskId")
            .and_then(serde_json::Value::as_str)
            .and_then(|raw| TaskId::new(raw).ok())
        else {
            return;
        };
        crate::wakeup::queued_task_changed(self, task_id);
    }
}
