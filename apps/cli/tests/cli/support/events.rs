//! Finite stream to exercise reconnect and snapshot refresh.
pub(crate) async fn events_route() -> impl axum::response::IntoResponse {
    ([("content-type","text/event-stream")], "data: {\"kind\":\"task.updated\",\"createdAtMs\":1,\"payload\":{}}\n\ndata: {\"kind\":\"task.queued\",\"createdAtMs\":2,\"payload\":{}}\n\n")
}
