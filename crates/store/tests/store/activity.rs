//! Worker Activity uploads, pages, and validation.

mod lifecycle_filter;
mod payload_limits;
mod provenance;
mod receipts;
mod uploads;

use protocol::ReasoningData;

use crate::support::*;

async fn claimed_task(key: &str) -> (HubStore, TaskRecord) {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition(key), key).await;
    (store, record)
}
