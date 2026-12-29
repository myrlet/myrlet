//! One-permit bridge from async Hub handlers to the single blocking SQLite writer.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use tokio::runtime::{Handle, RuntimeFlavor};
use tokio::sync::Semaphore;

use crate::error::StoreError;

/// Single-writer SQLite handle: one permit, one connection, never parked on an async worker.
pub struct BlockingSqlite {
    connection: Mutex<Connection>,
    writer: Semaphore,
}

impl BlockingSqlite {
    pub fn new(connection: Connection) -> Self {
        Self {
            connection: Mutex::new(connection),
            writer: Semaphore::new(1),
        }
    }

    /// Run `f` with exclusive access to the connection.
    ///
    /// A multi-thread Tokio runtime moves other tasks to sibling workers and blocks this
    /// worker via `block_in_place`; a current-thread runtime has no sibling worker to
    /// starve, so the closure simply runs inline.
    pub async fn call<T, F>(&self, f: F) -> Result<T, StoreError>
    where
        F: FnOnce(&mut Connection) -> Result<T, StoreError> + Send + 'static,
        T: Send + 'static,
    {
        self.call_timed(f, |_, _| {}).await
    }

    /// Report permit wait and hold durations after releasing the writer, even on SQL errors.
    pub(crate) async fn call_timed<T, F>(
        &self,
        f: F,
        report: impl FnOnce(Duration, Duration),
    ) -> Result<T, StoreError>
    where
        F: FnOnce(&mut Connection) -> Result<T, StoreError> + Send + 'static,
        T: Send + 'static,
    {
        let queued = Instant::now();
        let permit = self
            .writer
            .acquire()
            .await
            .map_err(|_| StoreError::internal("store writer is closed"))?;
        let acquired = Instant::now();
        let work = || match self.connection.lock() {
            Ok(mut guard) => f(&mut guard),
            Err(_) => Err(StoreError::internal("store connection lock is poisoned")),
        };
        let result = match Handle::try_current() {
            Ok(handle) if handle.runtime_flavor() == RuntimeFlavor::MultiThread => {
                tokio::task::block_in_place(work)
            }
            _ => work(),
        };
        let held = acquired.elapsed();
        drop(permit);
        report(acquired.duration_since(queued), held);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn timing_callback_runs_after_release_on_error() {
        let db = BlockingSqlite::new(Connection::open_in_memory().unwrap());
        let mut reported = false;
        let result = db
            .call_timed(
                |_| Err::<(), _>(StoreError::internal("test error")),
                |_, _| {
                    assert!(db.writer.try_acquire().is_ok());
                    assert!(db.connection.try_lock().is_ok());
                    reported = true;
                },
            )
            .await;
        assert!(result.is_err());
        assert!(reported);
    }
}
