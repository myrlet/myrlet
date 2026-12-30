//! Keep the process-wide backup hook isolated in each integration test binary.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use flate2::read::GzDecoder;
use protocol::LocalAdminCommand;
use store::HubStore;

use crate::common::T0;

pub(super) struct BackupPause {
    release: Arc<(Mutex<bool>, Condvar)>,
}

impl BackupPause {
    pub(super) fn release(&self) {
        let (lock, cvar) = &*self.release;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
}

pub(super) async fn start_paused_backup(
    store: &Arc<HubStore>,
    output: &Path,
) -> (BackupPause, tokio::task::JoinHandle<()>) {
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let entered = Arc::new(Mutex::new(Some(entered_tx)));
    let release_hook = Arc::clone(&release);
    store::test_support::set_backup_after_snapshot_hook(Arc::new(move || {
        if let Some(tx) = entered.lock().unwrap().take() {
            let _ = tx.send(());
        }
        let (lock, cvar) = &*release_hook;
        let guard = lock.lock().unwrap();
        let _ = cvar.wait_timeout_while(guard, Duration::from_secs(10), |done| !*done);
    }));

    let handle = tokio::spawn({
        let store = Arc::clone(store);
        let output = output.to_string_lossy().into_owned();
        async move {
            let (reply, events) = store
                .run_local_admin(LocalAdminCommand::Backup { output }, T0 + 5)
                .await
                .unwrap();
            assert!(reply.ok);
            assert!(events.is_empty());
            assert!(reply.backup.is_some());
        }
    });
    entered_rx.await.unwrap();
    (BackupPause { release }, handle)
}

pub(super) fn tar_entries(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let bytes = std::fs::read(path).unwrap();
    let decoder = GzDecoder::new(bytes.as_slice());
    let mut archive = tar::Archive::new(decoder);
    let mut entries = BTreeMap::new();
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let path = entry.path().unwrap().to_string_lossy().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        entries.insert(path, bytes);
    }
    entries
}
