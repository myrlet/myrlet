//! Direct HTTP writes share the daemon lock and replay the durable lifecycle queue.

use crate::support::*;
use protocol::InstanceLock;

const ID: &str = "R1DX502S605EFK24";

async fn mcp(home: &Path, url: &str, tool: &str, arguments: Value) -> Value {
    let input = json!({"jsonrpc":"2.0", "id":1, "method":"tools/call",
        "params":{"name":tool, "arguments":arguments}});
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = myrlet::run_with_io_with_stdin(
        &["mcp".to_owned()],
        |key| match key {
            "MYRLET_HOME" => Some(home.display().to_string()),
            "MYRLET_HUB_URL" => Some(url.to_owned()),
            _ => None,
        },
        &format!("{input}\n"),
        &mut stdout,
        &mut stderr,
    )
    .await;
    assert_eq!(
        code,
        ExitCode::SUCCESS,
        "{}",
        String::from_utf8_lossy(&stderr)
    );
    serde_json::from_slice::<Value>(&stdout).unwrap()["result"].clone()
}

#[tokio::test]
async fn worker_lock_fences_cli_and_stdio_pull_writes_before_opening_the_store() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let _guard = InstanceLock::acquire(&home.path().join("worker/worker.lock")).unwrap();
    for args in [
        vec!["claim"],
        vec!["claim", ID],
        vec!["progress", ID],
        vec!["result", ID],
        vec!["attach", ID, "missing.txt"],
        vec!["detach", ID, "art_1"],
        vec!["link", ID, "https://example.test"],
        vec!["unlink", ID, "link_1"],
        vec!["settle", ID, "--idle"],
        vec!["finish", ID],
        vec!["fail", ID],
    ] {
        let (code, _, err) = run_with_home(&args, &url, None, home.path()).await;
        assert_eq!(code, ExitCode::from(1), "{args:?}: {err}");
        assert!(err.contains("worker.lock"), "{args:?}: {err}");
    }
    for (tool, args) in [
        ("myrlet_claim_task", json!({})),
        (
            "myrlet_report_progress",
            json!({"task_id":ID,"progress":[]}),
        ),
        ("myrlet_report_result", json!({"task_id":ID,"text":"ok"})),
        (
            "myrlet_register_link",
            json!({"task_id":ID,"url":"https://example.test"}),
        ),
        (
            "myrlet_settle_task",
            json!({"task_id":ID,"outcome":"failed"}),
        ),
    ] {
        let result = mcp(home.path(), &url, tool, args).await;
        assert_eq!(result["isError"], true, "{tool}: {result}");
        assert!(
            result.to_string().contains("worker.lock"),
            "{tool}: {result}"
        );
    }
    assert!(hub.all().is_empty());
    assert!(!home.path().join("worker/tasks").exists());
}

#[derive(Default)]
struct Lifecycle {
    sent: Vec<Value>,
    lost_ack: Option<u64>,
    lock_path: PathBuf,
}

type Shared = Arc<Mutex<Lifecycle>>;

async fn report(State(state): State<Shared>, Json(body): Json<Value>) -> Response {
    let mut state = state.lock().unwrap();
    assert!(InstanceLock::acquire(&state.lock_path).is_err());
    let seq = body["seq"].as_u64().unwrap();
    let duplicate = state.sent.last() == Some(&body);
    state.sent.push(body);
    if state.lost_ack == Some(seq) {
        state.lost_ack = None;
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    Json(json!({"taskId":ID,"seq":seq,"duplicate":duplicate})).into_response()
}

async fn read_task(State(state): State<Shared>) -> Json<Value> {
    let state = state.lock().unwrap();
    let mut status = "starting";
    let mut released = false;
    for body in &state.sent {
        match body["event"]["kind"].as_str().unwrap() {
            "begin" => status = "running",
            "settle" if body["event"]["reason"] == "terminated" => status = "failed",
            "settle" => status = "closing",
            "finish" => {
                released = true;
                if status != "failed" {
                    status = "finished";
                }
            }
            other => panic!("unexpected event: {other}"),
        }
    }
    let mut read = task_read(status, claim());
    read["task"]["rounds"]["current"] = json!((status == "running").then_some(1));
    read["task"]["rounds"]["observed"] = json!(u32::from(status != "starting"));
    read["task"]["claimReleasedAtMs"] = json!(released.then_some(42));
    Json(read)
}

async fn pull_hub(lost_ack: Option<u64>) -> (String, tempfile::TempDir, Shared) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let home = short_worker_home("worker-bearer", &url);
    let state = Arc::new(Mutex::new(Lifecycle {
        lost_ack,
        lock_path: home.path().join("worker/worker.lock"),
        ..Default::default()
    }));
    let app = Router::new()
        .route(
            "/v1/worker/claim",
            post(|State(state): State<Shared>| async move {
                assert!(InstanceLock::acquire(&state.lock().unwrap().lock_path).is_err());
                Json(
                    json!({"taskId":ID,"slotId":"slot-1","executorKind":"claude",
                "task":{"title":"Pull","prompt":"Execute"},
                "context":{"spaceId":"general","workerId":"0000000000000000"}}),
                )
            }),
        )
        .route("/v1/worker/tasks/:id/lifecycle", post(report))
        .route("/v1/tasks/:id", get(read_task))
        .with_state(state.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, home, state)
}

async fn success(home: &Path, url: &str, args: &[&str]) -> String {
    let (code, stdout, stderr) = run_with_home(args, url, None, home).await;
    assert_eq!(code, ExitCode::SUCCESS, "{args:?}: {stderr}");
    stdout
}

fn record(home: &Path) -> Value {
    let bytes = std::fs::read(home.join(format!("worker/tasks/{ID}/task.json"))).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn pull_idle_replay_never_reopens_round_one_or_queues_a_second_settlement() {
    let (url, home, state) = pull_hub(Some(2)).await;
    let home = home.path();
    success(home, &url, &["claim", ID]).await;
    let (code, _, _) = run_with_home(&["settle", ID, "--idle"], &url, None, home).await;
    assert_ne!(code, ExitCode::SUCCESS);
    success(home, &url, &["settle", ID, "--idle"]).await;
    let context = success(home, &url, &["claim", ID]).await;
    assert!(context.contains("Current Round: none"));
    assert!(!context.contains("Progress file:"));
    success(home, &url, &["settle", ID, "--idle"]).await;
    let (code, _, _) = run_with_home(&["fail", ID], &url, None, home).await;
    assert_ne!(code, ExitCode::SUCCESS);
    success(home, &url, &["finish", ID]).await;
    let record = record(home);
    assert_eq!(record["rounds"].as_array().unwrap().len(), 1);
    assert_eq!(record["lifecycle"], json!({"nextSeq":4,"pending":[]}));
    let sent = &state.lock().unwrap().sent;
    assert_eq!(sent.len(), 4);
    assert_eq!(sent[1], sent[2]);
    assert_eq!(sent[3]["event"]["kind"], "finish");
}

#[tokio::test]
async fn pull_terminal_retries_only_replay_the_unacknowledged_suffix() {
    for (command, other, lost) in [("finish", "fail", 2), ("fail", "finish", 3)] {
        let (url, home, state) = pull_hub(Some(lost)).await;
        let home = home.path();
        success(home, &url, &["claim", ID]).await;
        let (code, _, _) = run_with_home(&[command, ID], &url, None, home).await;
        assert_ne!(code, ExitCode::SUCCESS);
        let pending = &record(home)["lifecycle"]["pending"];
        assert_eq!(pending[0]["seq"], lost);
        assert_eq!(
            pending.as_array().unwrap().last().unwrap()["event"]["kind"],
            "finish"
        );
        success(home, &url, &[command, ID]).await;
        success(home, &url, &[command, ID]).await;
        let (code, _, _) = run_with_home(&[other, ID], &url, None, home).await;
        assert_ne!(code, ExitCode::SUCCESS);
        assert_eq!(record(home)["lifecycle"], json!({"nextSeq":4,"pending":[]}));
        let sent = &state.lock().unwrap().sent;
        assert_eq!(sent.len(), 4);
        assert_eq!(sent[lost as usize - 1], sent[lost as usize]);
    }
}

#[tokio::test]
async fn pull_invalid_mcp_round_does_not_poison_the_next_lifecycle_write() {
    let (url, home, state) = pull_hub(None).await;
    let home = home.path();
    success(home, &url, &["claim", ID]).await;
    let before = record(home);
    for round in [0, 2] {
        let result = mcp(
            home,
            &url,
            "myrlet_settle_task",
            json!({"task_id":ID,"round_number":round,"outcome":"finished"}),
        )
        .await;
        assert_eq!(result["isError"], true, "{result}");
        assert_eq!(record(home), before);
    }
    success(home, &url, &["finish", ID]).await;
    assert_eq!(state.lock().unwrap().sent.len(), 3);
}

#[tokio::test]
async fn stopped_worker_records_are_not_pull_claims_even_without_a_lock_or_wss() {
    for case in ["uncertain", "process", "shim", "pending"] {
        let (url, home, state) = pull_hub(None).await;
        let home = home.path();
        success(home, &url, &["claim", ID]).await;
        let task = protocol::TaskId::new(ID).unwrap();
        let store = execution::TaskStore::open(home.join("worker/tasks")).unwrap();
        store
            .update(&task, |record| {
                if case == "uncertain" {
                    record.started_at_ms = None;
                    record.rounds.clear();
                    record.lifecycle = Default::default();
                    state.lock().unwrap().sent.clear();
                    return;
                }
                record.execution_ref = Some(protocol::ExecutionRef::new("resident".to_owned()));
                if case == "shim" {
                    record.shim_pid = Some(1234);
                    record.shim_socket = Some(record.task_dir.join("shim.sock"));
                }
                if case == "pending" {
                    record
                        .lifecycle
                        .enqueue(protocol::LifecycleEvent::Closing, 42);
                }
            })
            .unwrap()
            .unwrap();
        drop(store);
        let before = record(home);
        let reports = state.lock().unwrap().sent.clone();
        for command in ["claim", "finish", "fail"] {
            let (code, _, err) = run_with_home(&[command, ID], &url, None, home).await;
            assert_ne!(code, ExitCode::SUCCESS, "{case}: {command}");
            assert!(err.contains("resident Worker"), "{case}: {command}: {err}");
        }
        let result = mcp(
            home,
            &url,
            "myrlet_settle_task",
            json!({"task_id":ID,"outcome":"finished"}),
        )
        .await;
        assert_eq!(result["isError"], true, "{case}");
        assert_eq!(record(home), before, "{case}");
        assert_eq!(state.lock().unwrap().sent, reports, "{case}");
    }
}
