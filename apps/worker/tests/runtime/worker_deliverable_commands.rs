//! Local Deliverable command outcomes: confirmed, pending, and permanently rejected.
#![cfg(unix)]

use crate::support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use myrlet_protocol::{
    ensure_private_dir, write_private_file_atomic, DeliverableOutcome, ExecutorKind, LocalCommand,
    LocalReply, MyrletHome, SlotId, TaskId,
};
use myrlet_worker::{LocalTaskRecord, PendingArtifact, PendingLink, TaskStore};
use myrlet_worker_daemon::runtime::WorkerRuntime;
use myrlet_worker_daemon::WorkerConfig;
use support::DeliverableMode;
use tokio::sync::watch;

fn task_dir(home: &MyrletHome, task_id: &str) -> PathBuf {
    ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
    let dir = home.worker_tasks_dir().join(task_id);
    ensure_private_dir(&dir).expect("task dir");
    dir
}

fn seed_task(
    home: &MyrletHome,
    task_id: &str,
    artifacts: Vec<PendingArtifact>,
    links: Vec<PendingLink>,
) {
    let dir = task_dir(home, task_id);
    let mut record = LocalTaskRecord::new(
        TaskId::new(task_id),
        SlotId::new("slot-1"),
        ExecutorKind::Process,
        dir,
    );
    record.deliverable_artifacts = artifacts;
    record.deliverable_links = links;
    TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .register_if_absent(record)
        .expect("seed record");
}

fn stored(home: &MyrletHome, task_id: &str) -> LocalTaskRecord {
    TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .get(&TaskId::new(task_id))
        .expect("record")
}

fn source_file(home: &MyrletHome, name: &str, bytes: &[u8]) -> PathBuf {
    let path = home.worker_dir().join(name);
    write_private_file_atomic(&path, bytes).expect("source file");
    path
}

fn confirmed_artifact(dir: &Path, artifact_id: &str) -> PendingArtifact {
    PendingArtifact {
        artifact_id: artifact_id.into(),
        name: "existing.txt".into(),
        media_type: None,
        size_bytes: 1,
        sha256: myrlet_protocol::sha256_hex(b"x"),
        staged_path: dir.join("artifacts").join(artifact_id),
        confirmed: true,
        remove_pending: false,
    }
}

fn registered_link(link_id: &str) -> PendingLink {
    PendingLink {
        link_id: link_id.into(),
        title: Some("Existing".into()),
        url: "https://example.com/existing".into(),
        registered: true,
        remove_pending: false,
    }
}

async fn start_worker(
    hub: &mut support::StubHub,
    home: &MyrletHome,
    complete_handshake: bool,
) -> (
    tokio::task::JoinHandle<Result<(), myrlet_worker_daemon::RuntimeError>>,
    watch::Sender<bool>,
) {
    support::write_config(home, &support::process_yaml(&hub.url, 1, &["sleep 60"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(
        home.clone(),
        config,
        support::credentials(),
        support::boundary(),
    )
    .expect("run");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    // The first authenticated session is a startup requirement, so the handshake always
    // completes first; a scenario that needs the disconnected state then loses the Hub and
    // waits for the Worker to observe the loss before issuing a command.
    if complete_handshake {
        hub.complete_handshake().await;
    } else {
        hub.establish_then_lose().await;
    }
    let socket = home.worker_control_socket();
    assert!(
        support::eventually(
            || std::os::unix::net::UnixStream::connect(&socket).is_ok(),
            Duration::from_secs(5),
        )
        .await,
        "the Worker control socket is served"
    );
    (worker, shutdown)
}

fn command(socket: &Path, command: &LocalCommand) -> LocalReply {
    myrlet_protocol::send(socket, command).expect("control socket reachable")
}

fn artifact_add(task_id: &str, path: &Path) -> LocalCommand {
    LocalCommand::DeliverableArtifactAdd {
        task_id: TaskId::new(task_id),
        path: path.to_string_lossy().into_owned(),
    }
}

fn artifact_remove(task_id: &str, artifact_id: &str) -> LocalCommand {
    LocalCommand::DeliverableArtifactRemove {
        task_id: TaskId::new(task_id),
        artifact_id: artifact_id.into(),
    }
}

fn link_add(task_id: &str) -> LocalCommand {
    LocalCommand::DeliverableLinkAdd {
        task_id: TaskId::new(task_id),
        url: "https://example.com/report".into(),
        title: Some("Report".into()),
    }
}

fn link_remove(task_id: &str, link_id: &str) -> LocalCommand {
    LocalCommand::DeliverableLinkRemove {
        task_id: TaskId::new(task_id),
        link_id: link_id.into(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn artifact_add_and_remove_report_hub_confirmation() {
    let mut hub = support::start_with_deliverable_mode(DeliverableMode::Success).await;
    let (_directory, home) = support::temp_home();
    seed_task(&home, "task_artifact", Vec::new(), Vec::new());
    let (worker, shutdown) = start_worker(&mut hub, &home, true).await;
    let socket = home.worker_control_socket();
    let source = source_file(&home, "artifact.txt", b"artifact bytes");

    let added = command(&socket, &artifact_add("task_artifact", &source));
    assert!(added.local_receipt, "{added:?}");
    assert_eq!(added.hub_confirmed, Some(true), "{added:?}");
    assert_eq!(
        added.deliverable_outcome,
        Some(DeliverableOutcome::Confirmed),
        "{added:?}"
    );
    let artifact_id = added.artifact_id.expect("artifact id");
    let record = stored(&home, "task_artifact");
    let artifact = record
        .deliverable_artifacts
        .iter()
        .find(|artifact| artifact.artifact_id == artifact_id)
        .expect("confirmed artifact");
    assert!(artifact.confirmed);
    assert!(
        !artifact.staged_path.exists(),
        "a confirmed Artifact releases its staged copy"
    );

    let removed = command(&socket, &artifact_remove("task_artifact", &artifact_id));
    assert_eq!(removed.hub_confirmed, Some(true), "{removed:?}");
    assert_eq!(
        removed.deliverable_outcome,
        Some(DeliverableOutcome::Confirmed),
        "{removed:?}"
    );
    assert!(stored(&home, "task_artifact")
        .deliverable_artifacts
        .iter()
        .all(|artifact| artifact.artifact_id != artifact_id));

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn link_add_and_remove_report_hub_confirmation() {
    let mut hub = support::start_with_deliverable_mode(DeliverableMode::Success).await;
    let (_directory, home) = support::temp_home();
    seed_task(&home, "task_link", Vec::new(), Vec::new());
    let (worker, shutdown) = start_worker(&mut hub, &home, true).await;
    let socket = home.worker_control_socket();

    let added = command(&socket, &link_add("task_link"));
    assert_eq!(added.hub_confirmed, Some(true), "{added:?}");
    assert_eq!(
        added.deliverable_outcome,
        Some(DeliverableOutcome::Confirmed),
        "{added:?}"
    );
    let link_id = added.link_id.expect("link id");
    assert!(stored(&home, "task_link")
        .deliverable_links
        .iter()
        .any(|link| link.link_id == link_id && link.registered));

    let removed = command(&socket, &link_remove("task_link", &link_id));
    assert_eq!(removed.hub_confirmed, Some(true), "{removed:?}");
    assert_eq!(
        removed.deliverable_outcome,
        Some(DeliverableOutcome::Confirmed),
        "{removed:?}"
    );
    assert!(stored(&home, "task_link").deliverable_links.is_empty());

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn artifact_add_is_pending_while_disconnected() {
    let mut hub = support::start_with_deliverable_mode(DeliverableMode::Success).await;
    let (_directory, home) = support::temp_home();
    seed_task(&home, "task_offline", Vec::new(), Vec::new());
    let (worker, shutdown) = start_worker(&mut hub, &home, false).await;
    let socket = home.worker_control_socket();
    assert!(
        support::eventually(|| socket.exists(), Duration::from_secs(5)).await,
        "the Worker control socket is served before the handshake"
    );
    let source = source_file(&home, "offline.txt", b"offline artifact");

    let reply = command(&socket, &artifact_add("task_offline", &source));
    assert_eq!(reply.hub_confirmed, Some(false), "{reply:?}");
    assert_eq!(
        reply.deliverable_outcome,
        Some(DeliverableOutcome::Pending),
        "{reply:?}"
    );
    let artifact_id = reply.artifact_id.expect("artifact id");
    let record = stored(&home, "task_offline");
    let artifact = record
        .deliverable_artifacts
        .iter()
        .find(|artifact| artifact.artifact_id == artifact_id)
        .expect("pending artifact");
    assert!(!artifact.confirmed);
    assert!(artifact.staged_path.exists(), "the staged copy is retained");

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn artifact_add_is_pending_on_a_transient_failure() {
    let mut hub = support::start_with_deliverable_mode(DeliverableMode::Transient).await;
    let (_directory, home) = support::temp_home();
    seed_task(&home, "task_transient", Vec::new(), Vec::new());
    let (worker, shutdown) = start_worker(&mut hub, &home, true).await;
    let socket = home.worker_control_socket();
    let source = source_file(&home, "transient.txt", b"transient artifact");

    let reply = command(&socket, &artifact_add("task_transient", &source));
    assert_eq!(reply.hub_confirmed, Some(false), "{reply:?}");
    assert_eq!(
        reply.deliverable_outcome,
        Some(DeliverableOutcome::Pending),
        "{reply:?}"
    );
    let artifact_id = reply.artifact_id.expect("artifact id");
    let record = stored(&home, "task_transient");
    assert!(record
        .deliverable_artifacts
        .iter()
        .any(|artifact| artifact.artifact_id == artifact_id && !artifact.confirmed));

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn artifact_add_is_rejected_on_a_permanent_failure() {
    let mut hub = support::start_with_deliverable_mode(DeliverableMode::Reject).await;
    let (_directory, home) = support::temp_home();
    seed_task(&home, "task_reject", Vec::new(), Vec::new());
    let (worker, shutdown) = start_worker(&mut hub, &home, true).await;
    let socket = home.worker_control_socket();
    let source = source_file(&home, "reject.txt", b"rejected artifact");

    let reply = command(&socket, &artifact_add("task_reject", &source));
    assert_eq!(reply.hub_confirmed, Some(false), "{reply:?}");
    assert_eq!(
        reply.deliverable_outcome,
        Some(DeliverableOutcome::Rejected),
        "{reply:?}"
    );
    let record = stored(&home, "task_reject");
    assert!(
        record.deliverable_artifacts.is_empty(),
        "a permanent rejection discards the local intent: {record:?}"
    );

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn artifact_remove_is_pending_on_a_transient_failure_and_rejected_on_a_permanent_one() {
    for (mode, expected) in [
        (DeliverableMode::Transient, DeliverableOutcome::Pending),
        (DeliverableMode::Reject, DeliverableOutcome::Rejected),
    ] {
        let mut hub = support::start_with_deliverable_mode(mode).await;
        let (_directory, home) = support::temp_home();
        let dir = task_dir(&home, "task_remove");
        seed_task(
            &home,
            "task_remove",
            vec![confirmed_artifact(&dir, "art_remove")],
            Vec::new(),
        );
        let (worker, shutdown) = start_worker(&mut hub, &home, true).await;
        let socket = home.worker_control_socket();

        let reply = command(&socket, &artifact_remove("task_remove", "art_remove"));
        assert_eq!(
            reply.deliverable_outcome,
            Some(expected),
            "mode {mode:?}: {reply:?}"
        );
        assert_eq!(reply.hub_confirmed, Some(false), "mode {mode:?}: {reply:?}");
        let record = stored(&home, "task_remove");
        match expected {
            DeliverableOutcome::Pending => {
                assert!(
                    record
                        .deliverable_artifacts
                        .iter()
                        .any(|artifact| artifact.artifact_id == "art_remove"
                            && artifact.remove_pending),
                    "a pending removal keeps the retryable intent: mode {mode:?}"
                )
            }
            DeliverableOutcome::Rejected => assert!(
                record.deliverable_artifacts.is_empty(),
                "a permanent rejection discards the intent: mode {mode:?}"
            ),
            DeliverableOutcome::Confirmed => unreachable!("covered by the success test"),
        }

        support::stop_worker(worker, shutdown).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn link_remove_is_pending_on_a_transient_failure_and_rejected_on_a_permanent_one() {
    for (mode, expected) in [
        (DeliverableMode::Transient, DeliverableOutcome::Pending),
        (DeliverableMode::Reject, DeliverableOutcome::Rejected),
    ] {
        let mut hub = support::start_with_deliverable_mode(mode).await;
        let (_directory, home) = support::temp_home();
        seed_task(
            &home,
            "task_link_remove",
            Vec::new(),
            vec![registered_link("lnk_remove")],
        );
        let (worker, shutdown) = start_worker(&mut hub, &home, true).await;
        let socket = home.worker_control_socket();

        let reply = command(&socket, &link_remove("task_link_remove", "lnk_remove"));
        assert_eq!(
            reply.deliverable_outcome,
            Some(expected),
            "mode {mode:?}: {reply:?}"
        );
        assert_eq!(reply.hub_confirmed, Some(false), "mode {mode:?}: {reply:?}");
        let record = stored(&home, "task_link_remove");
        match expected {
            DeliverableOutcome::Pending => assert!(record
                .deliverable_links
                .iter()
                .any(|link| link.link_id == "lnk_remove" && link.remove_pending)),
            DeliverableOutcome::Rejected => assert!(record.deliverable_links.is_empty()),
            DeliverableOutcome::Confirmed => unreachable!("covered by the success test"),
        }

        support::stop_worker(worker, shutdown).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn artifact_remove_is_pending_while_disconnected() {
    let mut hub = support::start_with_deliverable_mode(DeliverableMode::Success).await;
    let (_directory, home) = support::temp_home();
    let dir = task_dir(&home, "task_offline_remove");
    seed_task(
        &home,
        "task_offline_remove",
        vec![confirmed_artifact(&dir, "art_offline")],
        Vec::new(),
    );
    let (worker, shutdown) = start_worker(&mut hub, &home, false).await;
    let socket = home.worker_control_socket();

    let reply = command(
        &socket,
        &artifact_remove("task_offline_remove", "art_offline"),
    );
    assert_eq!(reply.hub_confirmed, Some(false), "{reply:?}");
    assert_eq!(
        reply.deliverable_outcome,
        Some(DeliverableOutcome::Pending),
        "{reply:?}"
    );
    assert!(stored(&home, "task_offline_remove")
        .deliverable_artifacts
        .iter()
        .any(|artifact| artifact.artifact_id == "art_offline" && artifact.remove_pending));

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn link_add_is_rejected_on_a_permanent_failure() {
    let mut hub = support::start_with_deliverable_mode(DeliverableMode::Reject).await;
    let (_directory, home) = support::temp_home();
    seed_task(&home, "task_link_reject", Vec::new(), Vec::new());
    let (worker, shutdown) = start_worker(&mut hub, &home, true).await;
    let socket = home.worker_control_socket();

    let reply = command(&socket, &link_add("task_link_reject"));
    assert_eq!(reply.hub_confirmed, Some(false), "{reply:?}");
    assert_eq!(
        reply.deliverable_outcome,
        Some(DeliverableOutcome::Rejected),
        "{reply:?}"
    );
    assert!(stored(&home, "task_link_reject")
        .deliverable_links
        .is_empty());

    support::stop_worker(worker, shutdown).await;
}
