//! Non-destructive `worker.yaml` hot reload (`SIGHUP`).
//!
//! The candidate file goes through the same [`WorkerConfig::load`] validation as
//! `myrlet check config`. Only inventory/executor fields may change while the process
//! lives; connection and process-lifetime settings reject the whole reload atomically, and
//! the previous configuration, adapters, live Tasks, and Hub inventory stay untouched.
//!
//! A successful reload that changes the reported inventory queues it for the current WSS
//! session, which sends one immediate `worker.heartbeat` carrying the new inventory. The
//! Hub replaces its latest inventory under the current-connection fence and requests a
//! wakeup pass, so fleet views and scheduling eligibility update without reconnecting.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use execution::config::{ConfigError, WorkerConfig};
use protocol::WorkerInventory;

use super::RuntimeCore;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReloadOutcome {
    Unchanged,
    Applied { inventory_changed: bool },
}

/// The latest inventory waiting for one heartbeat refresh. Latest-only like metrics: a
/// second reload replaces an unsent snapshot, and an ordinary heartbeat never carries it.
#[derive(Default)]
pub(crate) struct PendingInventory {
    latest: Mutex<Option<WorkerInventory>>,
}

impl PendingInventory {
    pub(super) fn record(&self, inventory: WorkerInventory) {
        *self.latest.lock().unwrap_or_else(PoisonError::into_inner) = Some(inventory);
    }

    pub(super) fn take(&self) -> Option<WorkerInventory> {
        self.latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    pub(super) fn is_pending(&self) -> bool {
        self.latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }
}

impl RuntimeCore {
    /// Reload `worker.yaml` whenever the process receives `SIGHUP`.
    ///
    /// A rejected reload never stops the Worker or interrupts live Tasks; the error is
    /// logged and the previous active configuration remains in force.
    pub(super) async fn watch_reload_signal(self: Arc<Self>) {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::hangup()) {
            Ok(mut reload) => {
                while reload.recv().await.is_some() {
                    self.reload_from_disk();
                }
            }
            Err(error) => tracing::warn!(%error, "SIGHUP listener unavailable"),
        }
    }

    fn reload_from_disk(&self) {
        match self.try_reload_from_disk() {
            Ok(ReloadOutcome::Unchanged) => {
                tracing::info!("worker.yaml hot-reload found no changes");
            }
            Ok(ReloadOutcome::Applied { inventory_changed }) => {
                let inventory = self.inventory();
                tracing::info!(
                    slots = inventory.slots,
                    capabilities = inventory.capabilities.len(),
                    executors = inventory.executors.len(),
                    inventory_changed,
                    "worker.yaml hot-reloaded"
                );
            }
            Err(error) => tracing::error!(
                %error,
                path = ?self.home.worker_config(),
                "worker.yaml hot-reload rejected; keeping previous configuration"
            ),
        }
    }

    fn try_reload_from_disk(&self) -> Result<ReloadOutcome, ConfigError> {
        // The same load + validate path `myrlet check config` uses.
        let next = WorkerConfig::load(&self.home.worker_config())?;
        self.apply_reload(next)
    }

    fn apply_reload(&self, next: WorkerConfig) -> Result<ReloadOutcome, ConfigError> {
        let mut settings = self
            .settings
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        settings.config.validate_reload_from(&next)?;
        if settings.config == next {
            return Ok(ReloadOutcome::Unchanged);
        }
        let old_inventory = settings.config.inventory();
        let new_inventory = next.inventory();
        let built = execution::build_adapters(&next.executors);
        let mut adapters = HashMap::with_capacity(next.executors.len());
        for executor in &next.executors {
            let key = executor.key();
            // Reuse the live adapter instance when the launch definition is unchanged, so
            // its native session registry and any test-installed adapter survive a reload
            // that only changes models, capabilities, or slots.
            let existing = settings
                .config
                .executors
                .iter()
                .find(|old| old.key() == key)
                .filter(|old| old.same_launch_as(executor))
                .and_then(|_| settings.adapters.get(&key).cloned());
            let adapter = existing
                .or_else(|| built.get(&key).cloned())
                .expect("build_adapters covers every configured Executor");
            adapters.insert(key, adapter);
        }
        settings.config = next;
        settings.adapters = adapters;
        let inventory_changed = old_inventory != new_inventory;
        drop(settings);
        if inventory_changed {
            self.pending_inventory.record(new_inventory);
            self.inventory_sync.notify_one();
        }
        Ok(ReloadOutcome::Applied { inventory_changed })
    }
}
