//! Shared loopback Hub harness for the integration tests.
//!
//! Each test binary compiles this module separately, so helpers a given binary does not
//! use are expected rather than dead.
#![allow(dead_code, unused_imports)]

use std::sync::Arc;
pub use std::time::Duration;

use futures::{SinkExt, StreamExt};
use hub::{build_router, HubConfig, HubState};
use protocol::MyrletHome;
pub use protocol::{TaskId, WorkerId};
pub use serde_json::{json, Value};
use store::HubStore;
pub use tokio_tungstenite::tungstenite::client::IntoClientRequest;
pub use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;

/// Admin CLI credential seeded into every test Hub's store.
///
/// The Hub no longer accepts a Hub-wide environment token; each test Hub seeds this
/// ordinary revocable credential so existing scenarios exercise the real per-device path.
pub const ADMIN: &str = "hub-test-admin-token";
/// The stable credential ID seeded alongside [`ADMIN`].
pub const ADMIN_CREDENTIAL_ID: &str = "adm_test_000000000";

/// The `Myrlet-Connection-Id` header a Worker HTTP write must carry.
pub const CONNECTION_HEADER: &str = "Myrlet-Connection-Id";

/// Worker WSS client socket.
pub type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// One Hub listening on an ephemeral loopback port.
pub struct Hub {
    pub base: String,
    pub connect_url: String,
    pub(crate) state: Option<HubState>,
    /// Kept alive for the Hub's lifetime: `HubConfig` contains only the resolved path, so
    /// dropping this earlier would delete the home out from under the running Hub.
    pub(crate) _home: tempfile::TempDir,
}

fn config(ui_enabled: bool, home: &tempfile::TempDir) -> HubConfig {
    HubConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        home: MyrletHome::resolve(Some(home.path())).unwrap(),
        shutdown_timeout_ms: 1_000,
        ui_enabled,
        archive_retention_days: None,
        webhooks: Vec::new(),
        mcp: Default::default(),
    }
}

/// Start one Hub over an in-memory store and a real listener.
pub async fn start() -> Hub {
    start_with_ui(true).await
}

/// Start one Hub with the embedded Web UI explicitly enabled or disabled.
pub async fn start_with_ui(ui_enabled: bool) -> Hub {
    start_with_config(|config| config.ui_enabled = ui_enabled).await
}

/// Start one Hub after the caller adjusts the configuration (for example its Admin token).
pub async fn start_with_config(adjust: impl FnOnce(&mut HubConfig)) -> Hub {
    start_with_config_and_state(adjust, |_| {}).await
}

/// Start one Hub after adjusting both its configuration and shared state before serving.
pub async fn start_with_config_and_state(
    adjust_config: impl FnOnce(&mut HubConfig),
    adjust_state: impl FnOnce(&mut HubState),
) -> Hub {
    let home = tempfile::tempdir().unwrap();
    let mut config = config(true, &home);
    adjust_config(&mut config);
    let store = Arc::new(HubStore::open_in_memory().unwrap());
    let mut state = HubState::new(config, store);
    adjust_state(&mut state);
    start_state_serving(state, home).await
}

/// Start one Hub over an existing store, preserving all rows across a simulated restart.
pub async fn start_with_store(store: Arc<HubStore>, adjust: impl FnOnce(&mut HubConfig)) -> Hub {
    let home = tempfile::tempdir().unwrap();
    let mut config = config(true, &home);
    adjust(&mut config);
    start_serving(config, home, store).await
}

/// Start one Hub over a file-backed store in its own persistent home, so backup images and
/// startup reconciliation see the same on-disk state the HTTP routes use.
pub async fn start_file_backed() -> Hub {
    let home = tempfile::tempdir().unwrap();
    let config = config(true, &home);
    let store = Arc::new(HubStore::open(&config.home.hub_database()).unwrap());
    start_serving(config, home, store).await
}

async fn start_serving(config: HubConfig, home: tempfile::TempDir, store: Arc<HubStore>) -> Hub {
    let state = HubState::new(config, store);
    start_state_serving(state, home).await
}

async fn start_state_serving(state: HubState, home: tempfile::TempDir) -> Hub {
    state
        .store
        .seed_admin_credential(ADMIN_CREDENTIAL_ID.to_string(), ADMIN.to_string(), 0)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let _wakeup = hub::spawn_wakeup_loop(&state);
    let _webhooks = hub::spawn_webhook_loop(&state);
    let served = state.clone();
    tokio::spawn(async move { axum::serve(listener, build_router(served)).await.unwrap() });
    Hub {
        base: format!("http://{address}"),
        connect_url: format!("ws://{address}/v1/worker/connect"),
        state: Some(state),
        _home: home,
    }
}

impl Hub {
    /// Send one raw request and decode whatever JSON body comes back.
    pub async fn request(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        key: Option<&str>,
        body: Option<&str>,
    ) -> (u16, Value) {
        self.request_with(method, path, token, key, body, None)
            .await
    }

    /// Send one raw request with an explicit `Myrlet-Connection-Id` header.
    /// Send one request carrying a `Cookie` header (the Web Admin session).
    pub async fn request_with_cookie(
        &self,
        method: &str,
        path: &str,
        cookie: &str,
    ) -> (u16, Value) {
        let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
        let response = reqwest::Client::new()
            .request(method, format!("{}{path}", self.base))
            .header("Cookie", cookie)
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    /// Open the global SSE stream authenticated by the Web Admin cookie.
    pub async fn open_events_cookie(&self, cookie: &str) -> SseStream {
        let path = "/v1/events";
        let response = reqwest::Client::new()
            .get(format!("{}{path}", self.base))
            .header("Cookie", cookie)
            .header("Accept", "text/event-stream")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200, "SSE open rejected");
        SseStream::new(response)
    }

    pub async fn request_with(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        key: Option<&str>,
        body: Option<&str>,
        connection: Option<&str>,
    ) -> (u16, Value) {
        let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
        let mut request = reqwest::Client::new().request(method, format!("{}{path}", self.base));
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        if let Some(key) = key {
            request = request.header("Idempotency-Key", key);
        }
        if let Some(connection) = connection {
            request = request.header(CONNECTION_HEADER, connection);
        }
        if let Some(body) = body {
            request = request.body(body.to_string());
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    /// Force a Task's stored status directly for control-route state tests.
    pub async fn set_task_status(&self, task_id: &str, status: &str) {
        self.store()
            .execute_test_sql(format!(
                "UPDATE tasks SET status = '{status}' WHERE id = '{task_id}'"
            ))
            .await
            .unwrap();
    }

    pub async fn get_as(&self, path: &str, token: &str) -> (u16, Value) {
        self.request("GET", path, Some(token), None, None).await
    }

    pub async fn get_admin(&self, path: &str) -> (u16, Value) {
        self.get_as(path, ADMIN).await
    }

    pub async fn post_admin(
        &self,
        path: &str,
        key: Option<&str>,
        body: Option<&str>,
    ) -> (u16, Value) {
        self.request("POST", path, Some(ADMIN), key, body).await
    }

    /// Send one `POST` under an explicit Admin token (for collision tests).
    pub async fn post_admin_with(
        &self,
        token: &str,
        path: &str,
        key: Option<&str>,
        body: Option<&str>,
    ) -> (u16, Value) {
        self.request("POST", path, Some(token), key, body).await
    }

    /// The shared Hub state, for tests that need direct store access.
    pub fn state(&self) -> &HubState {
        self.state.as_ref().expect("Hub state is captured")
    }

    /// The store behind this Hub, for direct assertions.
    pub fn store(&self) -> &Arc<HubStore> {
        &self.state().store
    }

    /// Attempt the WSS upgrade with a raw token, returning the handshake result.
    pub async fn connect_with(
        &self,
        token: &str,
    ) -> Result<Socket, Box<tokio_tungstenite::tungstenite::Error>> {
        let mut request = self.connect_url.clone().into_client_request().unwrap();
        let bearer = HeaderValue::from_str(&format!("Bearer {token}")).unwrap();
        request.headers_mut().insert("authorization", bearer);
        tokio_tungstenite::connect_async(request)
            .await
            .map(|(socket, _)| socket)
            .map_err(Box::new)
    }

    /// A Worker HTTP write carrying `credential` and its current connection token.
    pub async fn post_worker(
        &self,
        path: &str,
        credential: &str,
        connection: &str,
        body: &str,
    ) -> (u16, Value) {
        self.request_with(
            "POST",
            path,
            Some(credential),
            None,
            Some(body),
            Some(connection),
        )
        .await
    }

    pub async fn patch_admin(&self, path: &str, body: Option<&str>) -> (u16, Value) {
        self.request("PATCH", path, Some(ADMIN), None, body).await
    }

    pub async fn delete_admin(&self, path: &str) -> (u16, Value) {
        self.request("DELETE", path, Some(ADMIN), None, None).await
    }

    /// Promote a Worker to the `owner` tier as Admin.
    pub async fn set_tier(&self, worker_id: &str, tier: &str) {
        let body = json!({ "permissionTier": tier }).to_string();
        let (status, response) = self
            .patch_admin(&format!("/v1/workers/{worker_id}"), Some(&body))
            .await;
        assert_eq!(status, 200, "set tier: {response}");
        assert_eq!(response["permissionTier"], tier);
    }

    /// Issue an enrollment code and redeem it in one step.
    pub async fn pair(&self) -> (String, String) {
        self.pair_as(None).await
    }

    /// Pair using a custom Admin token (for tests whose Hub does not use `ADMIN`).
    pub async fn pair_with_admin(&self, admin_token: &str) -> (String, String) {
        let issued = self
            .request(
                "POST",
                "/v1/enrollment-codes",
                Some(admin_token),
                None,
                Some("{}"),
            )
            .await;
        assert_eq!(issued.0, 200, "{}", issued.1);
        let body = json!({ "enrollmentCode": issued.1["enrollmentCode"] }).to_string();
        let paired = self
            .request("POST", "/v1/worker/pair", None, None, Some(&body))
            .await;
        assert!(paired.0 == 200, "pairing failed");
        let worker_id = paired.1["workerId"].as_str().unwrap().to_string();
        let credential = paired.1["credential"].as_str().unwrap().to_string();
        (worker_id, credential)
    }

    /// Issue an enrollment code that suggests `worker_id` and redeem it, so a revoked
    /// Worker ID can be re-paired explicitly.
    pub async fn pair_as(&self, worker_id: Option<&str>) -> (String, String) {
        let request = match worker_id {
            Some(worker_id) => json!({ "suggestedWorkerId": worker_id }).to_string(),
            None => "{}".to_string(),
        };
        let issued = self
            .post_admin("/v1/enrollment-codes", None, Some(&request))
            .await;
        assert_eq!(issued.0, 200, "{}", issued.1);
        let body = json!({ "enrollmentCode": issued.1["enrollmentCode"] }).to_string();
        let paired = self
            .request("POST", "/v1/worker/pair", None, None, Some(&body))
            .await;
        assert!(paired.0 == 200, "pairing failed");
        let body = &paired.1;
        let worker_id = body["workerId"].as_str().unwrap().to_string();
        let credential = body["credential"].as_str().unwrap().to_string();
        (worker_id, credential)
    }

    /// Connect a Worker over WSS and complete the `worker.hello` handshake.
    ///
    /// Returns the socket and the opaque `connectionId` every write must present.
    pub async fn connect(&self, worker_id: &str, credential: &str) -> (Socket, String) {
        self.connect_with_inventory(worker_id, credential, inventory())
            .await
    }

    /// Connect a Worker that reports an explicit inventory (for example a `process` Executor).
    pub async fn connect_with_inventory(
        &self,
        worker_id: &str,
        credential: &str,
        inventory: Value,
    ) -> (Socket, String) {
        self.connect_with_hello(worker_id, credential, inventory, Vec::new())
            .await
    }

    /// Connect a Worker whose `worker.hello` retains the given Task IDs.
    pub async fn connect_with_retained(
        &self,
        worker_id: &str,
        credential: &str,
        retained_task_ids: Vec<String>,
    ) -> (Socket, String) {
        self.connect_with_hello(worker_id, credential, inventory(), retained_task_ids)
            .await
    }

    async fn connect_with_hello(
        &self,
        worker_id: &str,
        credential: &str,
        inventory: Value,
        retained_task_ids: Vec<String>,
    ) -> (Socket, String) {
        let mut request = self.connect_url.clone().into_client_request().unwrap();
        let bearer = HeaderValue::from_str(&format!("Bearer {credential}")).unwrap();
        request.headers_mut().insert("authorization", bearer);
        let (mut socket, _) = tokio_tungstenite::connect_async(request).await.unwrap();
        let hello = json!({
            "kind": "worker.hello",
            "messageId": "msg_hello",
            "workerId": worker_id,
            "sentAtMs": 1,
            "payload": { "inventory": inventory, "retainedTaskIds": retained_task_ids },
        });
        socket.send(Message::Text(hello.to_string())).await.unwrap();
        let welcome = read_frame(&mut socket).await;
        assert_eq!(welcome["kind"], "hub.welcome");
        let connection_id = welcome["payload"]["connectionId"]
            .as_str()
            .expect("connectionId")
            .to_string();
        (socket, connection_id)
    }

    /// Approve a Worker so ordinary claim tests can proceed.
    pub async fn approve(&self, worker_id: &str) {
        self.approve_with(ADMIN, worker_id).await;
    }

    /// Approve a Worker using an explicit Admin token.
    pub async fn approve_with(&self, admin_token: &str, worker_id: &str) {
        let (status, body) = self
            .request(
                "POST",
                &format!("/v1/workers/{worker_id}/approve"),
                Some(admin_token),
                None,
                None,
            )
            .await;
        assert_eq!(status, 204, "{body}");
    }

    /// Pair, connect, and approve in one step.
    pub async fn enrolled(&self) -> (String, String, Socket, String) {
        let (worker_id, credential) = self.pair().await;
        let (socket, connection) = self.connect(&worker_id, &credential).await;
        self.approve(&worker_id).await;
        (worker_id, credential, socket, connection)
    }

    /// Submit one Task, consume the wakeup, and claim it for `slot-1`.
    pub async fn claim_one(
        &self,
        socket: &mut Socket,
        credential: &str,
        connection: &str,
        key: &str,
    ) -> String {
        self.claim_with_policy(socket, credential, connection, key, "auto")
            .await
    }

    pub async fn claim_with_policy(
        &self,
        socket: &mut Socket,
        credential: &str,
        connection: &str,
        key: &str,
        policy: &str,
    ) -> String {
        let definition = json!({ "title": "Verify", "prompt": "run the suite", "execution":{"completionPolicy":policy} }).to_string();
        let created = self
            .post_admin("/v1/tasks", Some(key), Some(&definition))
            .await;
        assert_eq!(created.0, 201, "{}", created.1);
        let task_id = created.1["task"]["id"].as_str().unwrap().to_string();
        assert_eq!(created.1["task"]["status"], "queued");

        let wakeup = read_frame(socket).await;
        assert_eq!(wakeup["kind"], "hub.wakeup");
        assert_eq!(wakeup["payload"]["taskId"], task_id);

        let claim = json!({ "taskId": task_id, "slotId": "slot-1" }).to_string();
        let claimed = self
            .post_worker("/v1/worker/claim", credential, connection, &claim)
            .await;
        assert_eq!(claimed.0, 200, "{}", claimed.1);
        task_id
    }
}

/// The body of one Worker claim for `slot-1`.
pub fn claim_body(task_id: &str) -> String {
    json!({ "taskId": task_id, "slotId": "slot-1" }).to_string()
}

/// Submit one authorized Task and return its id.
pub async fn queued_task(hub: &Hub, key: &str, title: &str) -> String {
    let definition = json!({ "title": title, "prompt": "p" }).to_string();
    let created = hub
        .post_admin("/v1/tasks", Some(key), Some(&definition))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    created.1["task"]["id"]
        .as_str()
        .expect("task id")
        .to_owned()
}

fn inventory() -> Value {
    json!({
        "slots": 1,
        "capabilities": ["shell"],
        "executors": [{"kind": "claude", "models": []}],
    })
}

/// Await the next `task.*`/`hub.*` frame as JSON.
pub async fn read_frame(socket: &mut Socket) -> Value {
    loop {
        let next = tokio::time::timeout(Duration::from_secs(5), socket.next()).await;
        let message = next.expect("timeout").expect("closed").expect("failed");
        match message {
            Message::Text(text) => return serde_json::from_str(text.as_str()).unwrap(),
            Message::Close(_) => panic!("socket closed before the expected frame"),
            _ => continue,
        }
    }
}

/// A unique-enough suffix for generated Worker frame IDs.
pub fn rand_suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

/// Read Hub frames until the next `task.control`, skipping wakeup hints.
pub async fn next_control(socket: &mut Socket) -> Value {
    loop {
        let frame = read_frame(socket).await;
        if frame["kind"] == "task.control" {
            return frame;
        }
    }
}

/// Assert no `task.control` frame arrives within the quiet window.
pub async fn assert_no_control_frame(socket: &mut Socket) {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(200);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return;
        }
        match tokio::time::timeout(remaining, read_frame(socket)).await {
            Err(_) => return,
            Ok(frame) => assert_ne!(
                frame["kind"], "task.control",
                "unexpected task.control frame: {frame}"
            ),
        }
    }
}

/// Send one authenticated `DELETE` and return the status and JSON body.
pub async fn delete(hub: &Hub, path: &str, token: &str) -> (u16, Value) {
    hub.request("DELETE", path, Some(token), None, None).await
}

/// Wait for the Hub to close the session.
pub async fn is_closed(socket: &mut Socket) -> bool {
    let closed = async {
        while let Some(message) = socket.next().await {
            if message.is_err() || matches!(message, Ok(Message::Close(_))) {
                return true;
            }
        }
        true
    };
    tokio::time::timeout(Duration::from_secs(5), closed)
        .await
        .unwrap_or(false)
}

/// Why one SSE read stopped without producing a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SseOutcome {
    /// The peer closed the stream normally (transport EOF). This is the only ending a
    /// server-initiated stream termination produces.
    Ended,
    /// No frame arrived before the read's deadline; the stream may still be alive.
    TimedOut,
    /// The transport reported an error, carrying its message. A reset or a dropped
    /// connection proves nothing about authorization and must never pass as `Ended`.
    TransportError(String),
}

/// One frame-preserving SSE reader.
///
/// Bytes are buffered across calls, so a frame split across transport chunks is completed
/// by a later call and multiple frames in one chunk are returned one at a time. No buffered
/// frame is ever discarded.
pub struct SseStream {
    response: reqwest::Response,
    pending: std::collections::VecDeque<Vec<u8>>, // sealed frames waiting to be decoded
    carry: Vec<u8>,                               // bytes of a frame still in progress
}

impl SseStream {
    /// Wrap an arbitrary HTTP response so unit tests can feed controlled chunks.
    pub fn from_response(response: reqwest::Response) -> Self {
        Self::new(response)
    }

    fn new(response: reqwest::Response) -> Self {
        Self {
            response,
            pending: std::collections::VecDeque::new(),
            carry: Vec::new(),
        }
    }

    /// Move every complete frame from `carry` onto the pending queue, in order.
    fn seal_frames(&mut self) {
        while let Some(index) = find_double_newline(&self.carry) {
            let frame: Vec<u8> = self.carry.drain(..index + 2).collect();
            self.pending.push_back(frame);
        }
    }

    /// The next decoded data frame, or the outcome that stopped this read.
    ///
    /// `timeout` bounds the whole call, not each transport chunk: a peer that dribbles
    /// bytes forever cannot keep one read alive past the deadline.
    pub async fn next(&mut self, timeout: Duration) -> Result<Option<Value>, SseOutcome> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if let Some(event) = self.take_queued() {
                return Ok(Some(event));
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            match tokio::time::timeout(remaining, self.response.chunk()).await {
                Err(_) => return Err(SseOutcome::TimedOut),
                Ok(Ok(Some(chunk))) => {
                    self.carry.extend_from_slice(&chunk);
                    self.seal_frames();
                }
                Ok(Ok(None)) => return Err(SseOutcome::Ended),
                Ok(Err(error)) => return Err(SseOutcome::TransportError(error.to_string())),
            }
        }
    }

    /// Decode the next queued frame, skipping frames that carry no `data:` line.
    fn take_queued(&mut self) -> Option<Value> {
        while let Some(frame) = self.pending.pop_front() {
            let data: Vec<String> = frame
                .split(|byte| *byte == b'\n')
                .filter_map(|line| line.strip_prefix(b"data: "))
                .map(|line| String::from_utf8_lossy(line).into_owned())
                .collect();
            if data.is_empty() {
                continue; // a comment-only or keepalive frame is not an event
            }
            return Some(serde_json::from_str(&data.join("\n")).expect("SSE data is JSON"));
        }
        None
    }
}

/// The first `\n\n` (or `\r\n\r\n` collapsed to newlines) frame boundary.
fn find_double_newline(buffer: &[u8]) -> Option<usize> {
    buffer.windows(2).position(|pair| pair == b"\n\n")
}

/// Read frames until one names `task_id`, failing on end or timeout.
pub async fn wait_for_task(stream: &mut SseStream, task_id: &str, timeout: Duration) -> Value {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match stream.next(remaining).await {
            Ok(Some(event)) if event["payload"]["taskId"] == task_id => return event,
            Ok(Some(_)) => continue,
            Ok(None) => panic!("stream ended before an event for {task_id}"),
            Err(outcome) => panic!("{outcome:?} before an event for {task_id}"),
        }
    }
}

/// Open the global SSE stream as `token` and assert it was authorized.
pub async fn open_events(hub: &Hub, token: &str) -> SseStream {
    open_events_to(hub, &hub.base, token).await
}

/// Open the global SSE stream against an alternate base URL (a backpressure proxy).
pub async fn open_events_to(hub: &Hub, base: &str, token: &str) -> SseStream {
    let path = "/v1/events";
    let response = reqwest::Client::new()
        .get(format!("{base}{path}"))
        .bearer_auth(token)
        .header("Accept", "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200, "SSE open rejected");
    let _ = hub;
    SseStream::new(response)
}

/// Drain an SSE stream until it ends, returning every frame it delivered.
///
/// Only a normal EOF counts as termination: a transport error or a timeout is a failed
/// expectation, not a successful authorization-driven end.
pub async fn collect_until_end(stream: &mut SseStream, timeout: Duration) -> Vec<Value> {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut frames = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match stream.next(remaining).await {
            Ok(Some(event)) => frames.push(event),
            Ok(None) | Err(SseOutcome::Ended) => return frames,
            Err(outcome) => panic!("the stream must end with EOF, not {outcome:?}"),
        }
    }
}

/// Send one Worker-direction JSON frame on a test socket.
pub async fn send_json(socket: &mut Socket, frame: Value) {
    socket
        .send(Message::Text(frame.to_string()))
        .await
        .expect("send worker frame");
}
