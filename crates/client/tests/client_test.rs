//! `Client` behavior verified against an in-process axum Hub stub.

#[path = "client_test/documents.rs"]
mod documents;
#[path = "client_test/downloads.rs"]
mod downloads;
#[path = "client_test/events.rs"]
mod events;
#[path = "client_test/inbox.rs"]
mod inbox;
#[path = "client_test/tasks.rs"]
mod tasks;
#[path = "client_test/transport.rs"]
mod transport;
#[path = "client_test/validation.rs"]
mod validation;
#[path = "client_test/workers.rs"]
mod workers;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use client::{Client, ClientError};
use futures::StreamExt;
use protocol::{PermissionTier, SpaceId, TaskDefinition, TaskId, WorkerId, WorkerUpdateRequest};
use serde_json::{json, Value};

async fn spawn(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{address}")
}

async fn admin_client(app: Router) -> Client {
    Client::new(spawn(app).await, "admin-token").unwrap()
}

fn snapshot() -> Value {
    json!({
        "generatedAtMs": 1_764_070_000_500i64,
        "tasksTruncated": false,
        "totalTasks": 0,
        "workers": [],
        "tasks": []
    })
}

fn task_receipt() -> Value {
    json!({"id": "ABCDEFGHJKMNPQRS", "status":"queued", "ownerWorkerId":null})
}

/// One recorded request: method, path, and an optional key or body payload.
type RecordedRequest = (String, String, Option<String>);

#[derive(Clone, Default)]
struct SeenPaths(Arc<Mutex<Vec<RecordedRequest>>>);
