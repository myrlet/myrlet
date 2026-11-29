//! Live `worker.yaml` watching: validate a replacement before activating it.
//!
//! An invalid edit keeps the last valid runtime configuration and logs a local diagnosis.
//! A **scheduling-relevant** change (Slots, capabilities, Executor kinds) reconnects so the
//! next `worker.hello` carries the new inventory; there is no separate inventory frame, no
//! acknowledgement, and no revision. A **local-only** change (`shutdownTimeoutMs`, Executor
//! `path` / `args`) applies without reconnecting. `hub` and `hubCaFile` take effect only
//! after a restart, so the live connection target never moves.

use std::path::Path;
use std::sync::PoisonError;
use std::time::{Duration, SystemTime};

use crate::config::WorkerConfig;

use super::RuntimeCore;

const CONFIG_POLL: Duration = Duration::from_secs(1);

/// One stable identity for the file contents currently loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    modified: Option<SystemTime>,
    len: u64,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let metadata = std::fs::metadata(path).ok()?;
    Some(Stamp {
        modified: metadata.modified().ok(),
        len: metadata.len(),
    })
}

impl RuntimeCore {
    /// Poll `worker.yaml` until the process exits.
    pub(super) async fn watch_config(self: std::sync::Arc<Self>) {
        let path = self.home.worker_config();
        let mut last = stamp(&path);
        let mut ticker = tokio::time::interval(CONFIG_POLL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            let current = stamp(&path);
            if current == last {
                continue;
            }
            last = current;
            // Only a changed file is reread, so an editor's atomic replace is seen once and
            // an invalid edit is diagnosed without retrying the same bytes.
            match WorkerConfig::load(&path) {
                Ok(config) => self.activate(config),
                Err(error) => tracing::warn!(
                    %error,
                    path = %path.display(),
                    "worker.yaml is invalid; keeping the last valid runtime configuration"
                ),
            }
        }
    }

    /// Activate one validated replacement. Only a scheduling-relevant change reconnects.
    fn activate(&self, config: WorkerConfig) {
        let (current_hub, current_ca) = {
            let state = self.state();
            (state.config.hub.clone(), state.config.hub_ca_file.clone())
        };
        if config.hub != current_hub || config.hub_ca_file != current_ca {
            tracing::warn!(
                hub = %config.hub,
                current = %current_hub,
                "hub or hubCaFile changes need a Worker restart; keeping the live connection"
            );
        }
        let scheduling_changed = {
            let state = self.state();
            state.inventory != config.inventory()
        };
        let mut next = config;
        next.hub = current_hub; // the live connection target never moves
        next.hub_ca_file = current_ca;
        let inventory = next.inventory();
        let adapters = next.build_adapters().into_iter().collect();
        {
            let mut state = self.state.write().unwrap_or_else(PoisonError::into_inner);
            state.config = next;
            state.inventory = inventory;
            state.adapters = adapters;
        }
        if scheduling_changed {
            // Reconnect so `worker.hello` carries the new inventory to the Hub. Clearing the
            // session token makes the session loop treat this as a lost connection.
            tracing::info!("worker.yaml scheduling change activated; reconnecting");
            self.clear_connection();
            self.reconnect.notify_one();
        } else {
            tracing::info!("worker.yaml reloaded; the reported inventory is unchanged");
        }
    }
}
