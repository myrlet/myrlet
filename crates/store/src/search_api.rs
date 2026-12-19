//! Async `HubStore` facade for read-only full-text search.

use protocol::SearchResponse;

use crate::access::Coordinator;
use crate::search::{self, SearchRequest};

store_facade! {
    conn,
    search(caller: Coordinator, request: SearchRequest) -> SearchResponse {
        search::search(conn, &caller, &request)
    }
}
