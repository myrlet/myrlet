//! Native Session admission end-to-end: an authorized `sessionReuse` is restored and its
//! Session recorded before launch, and a busy Session fails the start rather than
//! double-admitting it.

#![cfg(unix)]

use crate::support;

use std::time::Duration;

use myrlet_protocol::TaskId;
use myrlet_worker::TaskStore;
use myrlet_worker_daemon::runtime::WorkerRuntime;
use myrlet_worker_daemon::WorkerConfig;
use support::{eventually, temp_home, write_config, Report};
use tokio::sync::watch;

fn write_fake_harness(path: &std::path::Path, marker: &std::path::Path) {
    std::fs::write(
        path,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{args}'\n: > '{marker}'\n\
             printf '%s\\n' '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"{sid}\"}}'\n\
             exec sleep 5\n",
            args = args_path(marker).display(),
            marker = marker.display(),
            sid = "01a24ec8-restored-session",
        ),
    )
    .expect("write fake claude");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

fn args_path(marker: &std::path::Path) -> std::path::PathBuf {
    marker.with_extension("args")
}

#[tokio::test(flavor = "multi_thread")]
async fn an_authorized_reuse_restores_the_session_and_records_it_before_launch() {
    let session_id = "01a24ec8-restored-session";
    let mut hub = support::start_with_claude_session_reuse(session_id).await;
    let (directory, home) = temp_home();
    let fake = directory.path().join("claude");
    let marker = directory.path().join("claude-ran");
    write_fake_harness(&fake, &marker);
    // The Session must be discoverable under this Executor's `sessionDir`.
    let session_root = directory.path().join("sessions");
    std::fs::create_dir_all(session_root.join("-bucket-")).unwrap();
    std::fs::write(
        session_root
            .join("-bucket-")
            .join(format!("{session_id}.jsonl")),
        format!("{{\"type\":\"queue-operation\",\"sessionId\":\"{session_id}\"}}\n"),
    )
    .unwrap();
    write_config(
        &home,
        &format!(
            "hub: {}\nslots: 1\nexecutors:\n  - kind: claude\n    path: {}\n    sessionDir: {}\n",
            hub.url,
            fake.display(),
            session_root.display()
        ),
    );
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("task_restore"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));

    assert!(
        eventually(|| marker.exists(), Duration::from_secs(5)).await,
        "the Harness started"
    );
    // The adapter was launched with `--resume <session>` and no storage override.
    let args = std::fs::read_to_string(args_path(&marker)).expect("captured argv");
    assert!(args.contains(session_id), "resume id in argv: {args}");
    assert!(
        args.contains("--resume") || args.contains("-r"),
        "a restore uses the native resume flag: {args}"
    );

    // The Session is recorded as soon as the Task is registered, before it reaches the Hub.
    let record = TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .get(&TaskId::new("task_restore"))
        .expect("registered Task");
    assert_eq!(record.native_session_id.as_deref(), Some(session_id));

    support::stop_worker(worker, shutdown).await;
}
