//! Local Deliverable command outcomes: confirmed, pending, and permanently rejected.
#![cfg(unix)]

use crate::support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use execution::{LocalRound, LocalTaskRecord, PendingArtifact, PendingLink, TaskStore};
use protocol::{
    ensure_private_dir, write_private_file_atomic, DeliverableOutcome, ExecutorKind, LocalCommand,
    LocalReply, MyrletHome, SlotId, TaskId,
};
use support::{DelayedArtifactReply, DeliverableMode};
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
        TaskId::new(task_id).unwrap(),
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
        .get(&TaskId::new(task_id).unwrap())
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
        sha256: protocol::sha256_hex(b"x"),
        source_round_number: None,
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
        source_round_number: None,
        registered: true,
        remove_pending: false,
    }
}

async fn start_worker(
    hub: &mut support::StubHub,
    home: &MyrletHome,
    complete_handshake: bool,
) -> (
    tokio::task::JoinHandle<Result<(), worker::RuntimeError>>,
    watch::Sender<bool>,
) {
    support::write_config(home, &support::process_yaml(&hub.url, 1, &["sleep 60"]));
    let (worker, shutdown) = support::spawn_configured(home);
    if complete_handshake {
        hub.complete_handshake().await;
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
    protocol::send(socket, command).expect("control socket reachable")
}

fn artifact_add(task_id: &str, path: &Path) -> LocalCommand {
    LocalCommand::Attach {
        task_id: TaskId::new(task_id).unwrap(),
        path: path.to_string_lossy().into_owned(),
    }
}

fn artifact_remove(task_id: &str, artifact_id: &str) -> LocalCommand {
    LocalCommand::Detach {
        task_id: TaskId::new(task_id).unwrap(),
        artifact_id: artifact_id.into(),
    }
}

fn link_add(task_id: &str) -> LocalCommand {
    LocalCommand::Link {
        task_id: TaskId::new(task_id).unwrap(),
        url: "https://example.com/report".into(),
        title: Some("Report".into()),
    }
}

fn link_remove(task_id: &str, link_id: &str) -> LocalCommand {
    LocalCommand::Unlink {
        task_id: TaskId::new(task_id).unwrap(),
        link_id: link_id.into(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn artifact_add_and_remove_report_hub_confirmation() {
    let mut hub = support::start_with_deliverable_mode(DeliverableMode::Success).await;
    let (_directory, home) = support::temp_home();
    seed_task(&home, "096KQXCH8H9X1EX7", Vec::new(), Vec::new());
    let (worker, shutdown) = start_worker(&mut hub, &home, true).await;
    let socket = home.worker_control_socket();
    let source = source_file(&home, "artifact.txt", b"artifact bytes");

    let added = command(&socket, &artifact_add("096KQXCH8H9X1EX7", &source));
    assert!(added.local_receipt, "{added:?}");
    assert_eq!(added.hub_confirmed, Some(true), "{added:?}");
    assert_eq!(
        added.deliverable_outcome,
        Some(DeliverableOutcome::Confirmed),
        "{added:?}"
    );
    let artifact_id = added.artifact_id.expect("artifact id");
    let record = stored(&home, "096KQXCH8H9X1EX7");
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

    let removed = command(&socket, &artifact_remove("096KQXCH8H9X1EX7", &artifact_id));
    assert_eq!(removed.hub_confirmed, Some(true), "{removed:?}");
    assert_eq!(
        removed.deliverable_outcome,
        Some(DeliverableOutcome::Confirmed),
        "{removed:?}"
    );
    assert!(stored(&home, "096KQXCH8H9X1EX7")
        .deliverable_artifacts
        .iter()
        .all(|artifact| artifact.artifact_id != artifact_id));

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn link_add_and_remove_report_hub_confirmation() {
    let mut hub = support::start_with_deliverable_mode(DeliverableMode::Success).await;
    let (_directory, home) = support::temp_home();
    seed_task(&home, "NM1238ZKS0NX9PP9", Vec::new(), Vec::new());
    let (worker, shutdown) = start_worker(&mut hub, &home, true).await;
    let socket = home.worker_control_socket();

    let added = command(&socket, &link_add("NM1238ZKS0NX9PP9"));
    assert_eq!(added.hub_confirmed, Some(true), "{added:?}");
    assert_eq!(
        added.deliverable_outcome,
        Some(DeliverableOutcome::Confirmed),
        "{added:?}"
    );
    let link_id = added.link_id.expect("link id");
    assert!(stored(&home, "NM1238ZKS0NX9PP9")
        .deliverable_links
        .iter()
        .any(|link| link.link_id == link_id && link.registered));

    let removed = command(&socket, &link_remove("NM1238ZKS0NX9PP9", &link_id));
    assert_eq!(removed.hub_confirmed, Some(true), "{removed:?}");
    assert_eq!(
        removed.deliverable_outcome,
        Some(DeliverableOutcome::Confirmed),
        "{removed:?}"
    );
    assert!(stored(&home, "NM1238ZKS0NX9PP9")
        .deliverable_links
        .is_empty());

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn artifact_add_is_pending_while_disconnected() {
    let mut hub = support::start_with_deliverable_mode(DeliverableMode::Success).await;
    let (_directory, home) = support::temp_home();
    seed_task(&home, "XKAW4Z9B0P8X28DE", Vec::new(), Vec::new());
    let (worker, shutdown) = start_worker(&mut hub, &home, false).await;
    let socket = home.worker_control_socket();
    assert!(
        support::eventually(|| socket.exists(), Duration::from_secs(5)).await,
        "the Worker control socket is served before the handshake"
    );
    let source = source_file(&home, "offline.txt", b"offline artifact");

    let reply = command(&socket, &artifact_add("XKAW4Z9B0P8X28DE", &source));
    assert_eq!(reply.hub_confirmed, Some(false), "{reply:?}");
    assert_eq!(
        reply.deliverable_outcome,
        Some(DeliverableOutcome::Pending),
        "{reply:?}"
    );
    let artifact_id = reply.artifact_id.expect("artifact id");
    let record = stored(&home, "XKAW4Z9B0P8X28DE");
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
    seed_task(&home, "B5457R41ES26E6GT", Vec::new(), Vec::new());
    let (worker, shutdown) = start_worker(&mut hub, &home, true).await;
    let socket = home.worker_control_socket();
    let source = source_file(&home, "transient.txt", b"transient artifact");

    let reply = command(&socket, &artifact_add("B5457R41ES26E6GT", &source));
    assert_eq!(reply.hub_confirmed, Some(false), "{reply:?}");
    assert_eq!(
        reply.deliverable_outcome,
        Some(DeliverableOutcome::Pending),
        "{reply:?}"
    );
    let artifact_id = reply.artifact_id.expect("artifact id");
    let record = stored(&home, "B5457R41ES26E6GT");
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
    seed_task(&home, "1801B4FZ6N28EER5", Vec::new(), Vec::new());
    let (worker, shutdown) = start_worker(&mut hub, &home, true).await;
    let socket = home.worker_control_socket();
    let source = source_file(&home, "reject.txt", b"rejected artifact");

    let reply = command(&socket, &artifact_add("1801B4FZ6N28EER5", &source));
    assert_eq!(reply.hub_confirmed, Some(false), "{reply:?}");
    assert_eq!(
        reply.deliverable_outcome,
        Some(DeliverableOutcome::Rejected),
        "{reply:?}"
    );
    let record = stored(&home, "1801B4FZ6N28EER5");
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
        let dir = task_dir(&home, "X75VGDWYHSC11X35");
        seed_task(
            &home,
            "X75VGDWYHSC11X35",
            vec![confirmed_artifact(&dir, "art_remove")],
            Vec::new(),
        );
        let (worker, shutdown) = start_worker(&mut hub, &home, true).await;
        let socket = home.worker_control_socket();

        let reply = command(&socket, &artifact_remove("X75VGDWYHSC11X35", "art_remove"));
        assert_eq!(
            reply.deliverable_outcome,
            Some(expected),
            "mode {mode:?}: {reply:?}"
        );
        assert_eq!(reply.hub_confirmed, Some(false), "mode {mode:?}: {reply:?}");
        let record = stored(&home, "X75VGDWYHSC11X35");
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
            "BBMAYKC8NVVC7E71",
            Vec::new(),
            vec![registered_link("lnk_remove")],
        );
        let (worker, shutdown) = start_worker(&mut hub, &home, true).await;
        let socket = home.worker_control_socket();

        let reply = command(&socket, &link_remove("BBMAYKC8NVVC7E71", "lnk_remove"));
        assert_eq!(
            reply.deliverable_outcome,
            Some(expected),
            "mode {mode:?}: {reply:?}"
        );
        assert_eq!(reply.hub_confirmed, Some(false), "mode {mode:?}: {reply:?}");
        let record = stored(&home, "BBMAYKC8NVVC7E71");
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
    let dir = task_dir(&home, "94N8EW0E2KQCCCY5");
    seed_task(
        &home,
        "94N8EW0E2KQCCCY5",
        vec![confirmed_artifact(&dir, "art_offline")],
        Vec::new(),
    );
    let (worker, shutdown) = start_worker(&mut hub, &home, false).await;
    let socket = home.worker_control_socket();

    let reply = command(&socket, &artifact_remove("94N8EW0E2KQCCCY5", "art_offline"));
    assert_eq!(reply.hub_confirmed, Some(false), "{reply:?}");
    assert_eq!(
        reply.deliverable_outcome,
        Some(DeliverableOutcome::Pending),
        "{reply:?}"
    );
    assert!(stored(&home, "94N8EW0E2KQCCCY5")
        .deliverable_artifacts
        .iter()
        .any(|artifact| artifact.artifact_id == "art_offline" && artifact.remove_pending));

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn link_add_is_rejected_on_a_permanent_failure() {
    let mut hub = support::start_with_deliverable_mode(DeliverableMode::Reject).await;
    let (_directory, home) = support::temp_home();
    seed_task(&home, "BJYYXRJTCPTQ9GSP", Vec::new(), Vec::new());
    let (worker, shutdown) = start_worker(&mut hub, &home, true).await;
    let socket = home.worker_control_socket();

    let reply = command(&socket, &link_add("BJYYXRJTCPTQ9GSP"));
    assert_eq!(reply.hub_confirmed, Some(false), "{reply:?}");
    assert_eq!(
        reply.deliverable_outcome,
        Some(DeliverableOutcome::Rejected),
        "{reply:?}"
    );
    assert!(stored(&home, "BJYYXRJTCPTQ9GSP")
        .deliverable_links
        .is_empty());

    support::stop_worker(worker, shutdown).await;
}

/// A pending Artifact whose staged copy disappeared before it was uploaded is unrecoverable:
/// the intent (and the cleanup blocking it) is released rather than retried forever.
#[tokio::test(flavor = "multi_thread")]
async fn a_missing_staged_copy_is_discarded_as_unrecoverable() {
    let mut hub = support::start_with_deliverable_mode(DeliverableMode::Success).await;
    let (_directory, home) = support::temp_home();
    let dir = task_dir(&home, "AAAA1111BBBB2222");
    // A pending, never-uploaded intent whose staged file does not exist.
    let missing = dir.join("artifacts").join("art_missing");
    let artifact = PendingArtifact {
        artifact_id: "art_missing".into(),
        name: "missing.bin".into(),
        media_type: None,
        size_bytes: 16,
        sha256: protocol::sha256_hex(b"0123456789abcdef"),
        source_round_number: None,
        staged_path: missing.clone(),
        confirmed: false,
        remove_pending: false,
    };
    assert!(!missing.exists(), "the staged copy is deliberately absent");
    seed_task(&home, "AAAA1111BBBB2222", vec![artifact], Vec::new());
    let (worker, shutdown) = start_worker(&mut hub, &home, true).await;

    // The registration is acknowledged, then the missing staged copy ends the intent.
    assert!(
        support::eventually(
            || stored(&home, "AAAA1111BBBB2222")
                .deliverable_artifacts
                .is_empty(),
            Duration::from_secs(10),
        )
        .await,
        "an unrecoverable missing staged copy is discarded: {:?}",
        stored(&home, "AAAA1111BBBB2222").deliverable_artifacts
    );

    support::stop_worker(worker, shutdown).await;
}

/// A staged copy that is shorter than its declared size cannot be published: the intent is
/// discarded instead of being retried, so it cannot block Task cleanup indefinitely.
#[tokio::test(flavor = "multi_thread")]
async fn a_truncated_staged_copy_is_discarded_as_unrecoverable() {
    let mut hub = support::start_with_deliverable_mode(DeliverableMode::Success).await;
    let (_directory, home) = support::temp_home();
    let dir = task_dir(&home, "CCCC3333DDDD4444");
    ensure_private_dir(&dir.join("artifacts")).expect("artifacts dir");
    let staged = dir.join("artifacts").join("art_short");
    // Two bytes on disk, sixteen declared: the upload can never complete.
    write_private_file_atomic(&staged, b"hi").expect("staged bytes");
    let artifact = PendingArtifact {
        artifact_id: "art_short".into(),
        name: "short.bin".into(),
        media_type: None,
        size_bytes: 16,
        sha256: protocol::sha256_hex(b"0123456789abcdef"),
        source_round_number: None,
        staged_path: staged.clone(),
        confirmed: false,
        remove_pending: false,
    };
    seed_task(&home, "CCCC3333DDDD4444", vec![artifact], Vec::new());
    let (worker, shutdown) = start_worker(&mut hub, &home, true).await;

    assert!(
        support::eventually(
            || stored(&home, "CCCC3333DDDD4444")
                .deliverable_artifacts
                .is_empty(),
            Duration::from_secs(10),
        )
        .await,
        "a truncated staged copy is discarded: {:?}",
        stored(&home, "CCCC3333DDDD4444").deliverable_artifacts
    );
    assert!(!staged.exists(), "the discarded intent releases its copy");

    support::stop_worker(worker, shutdown).await;
}

/// A Deliverable write rejected with `409 StaleWrite` must drop the superseded session and
/// reconnect under the fresh token — the same recovery every other report path performs. The
/// rejection's error field names the Task, so the connection token must come from the write
/// itself; using the wrong value would leave the Worker retrying on a dead session forever.
#[tokio::test(flavor = "multi_thread")]
async fn a_stale_deliverable_write_forces_a_reconnect_and_confirms() {
    let mut hub = support::start_with_deliverable_mode(DeliverableMode::Success).await;
    let (_directory, home) = support::temp_home();
    seed_task(&home, "5XV1GA4G3N7MT80Z", Vec::new(), Vec::new());
    let (worker, shutdown) = start_worker(&mut hub, &home, false).await;
    let socket = home.worker_control_socket();
    let source = source_file(&home, "artifact.txt", b"artifact bytes");

    // Advertise a superseded token: the first Deliverable write is refused stale.
    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame_with(
        "conn_superseded",
        5_000,
        20_000,
    ));

    let reply = command(&socket, &artifact_add("5XV1GA4G3N7MT80Z", &source));
    assert_eq!(reply.hub_confirmed, Some(false), "{reply:?}");
    assert_eq!(
        reply.deliverable_outcome,
        Some(DeliverableOutcome::Pending),
        "{reply:?}"
    );
    let artifact_id = reply.artifact_id.expect("artifact id");

    // The stale rejection must force a reconnect under the fresh token.
    hub.rotate_connection("conn_fresh");
    hub.expect_authorized().await;
    while hub.next_frame().await["kind"] != "worker.hello" {}
    hub.send_welcome(5_000, 20_000);

    // On the fresh connection the pending Artifact retries and is confirmed.
    assert!(
        support::eventually(
            || {
                stored(&home, "5XV1GA4G3N7MT80Z")
                    .deliverable_artifacts
                    .iter()
                    .any(|artifact| artifact.artifact_id == artifact_id && artifact.confirmed)
            },
            Duration::from_secs(10),
        )
        .await,
        "the pending Artifact is confirmed after the reconnect"
    );

    support::stop_worker(worker, shutdown).await;
}

/// Hold connection A's Artifact PUT until a replacement connection B is current, then return
/// the configured 409 classification. The response must never drop B, and the classification
/// must either retain the intent for B (coded `StaleWrite`) or discard it permanently
/// (domain conflict or malformed 409) without a false confirmation.
async fn delayed_artifact_409(
    task_id: &str,
    reply: DelayedArtifactReply,
    expected_outcome: DeliverableOutcome,
    expected_attempts: usize,
) {
    let gate = Arc::new(tokio::sync::Notify::new());
    let mut hub = support::start_with_delayed_artifact_reply(gate.clone(), reply).await;
    let (_directory, home) = support::temp_home();
    seed_task(&home, task_id, Vec::new(), Vec::new());
    let (worker, shutdown) = start_worker(&mut hub, &home, false).await;
    let socket = home.worker_control_socket();
    hub.complete_handshake().await;
    let source = source_file(&home, "delayed.txt", b"delayed artifact bytes");

    let add = artifact_add(task_id, &source);
    let command_socket = socket.clone();
    let attach = tokio::task::spawn_blocking(move || command(&command_socket, &add));

    // The first PUT has passed the stub's connection check and is now held. Rotate the token
    // and reconnect before releasing it, so B is current when A's response arrives.
    assert!(
        support::eventually(|| hub.artifact_attempts() == 1, Duration::from_secs(5)).await,
        "the Artifact PUT was not held at the stub Hub"
    );
    hub.rotate_connection("conn_b");
    hub.disconnect_worker();
    hub.expect_authorized().await;
    while hub.next_frame().await["kind"] != "worker.hello" {}
    // A short heartbeat interval plus a post-welcome heartbeat proves the Worker processed
    // `hub.welcome` and installed session B before the held 409 is released. Without that
    // ordering the delayed response can race ahead of the welcome and be classified against
    // the superseded or absent session.
    hub.send_welcome(100, 20_000);
    while hub.next_frame().await["kind"] != "worker.heartbeat" {}
    assert_eq!(hub.connection_count(), 2, "A was replaced by B");

    gate.notify_one();
    let reply = attach.await.expect("attach command joined");
    assert_eq!(reply.hub_confirmed, Some(false), "{reply:?}");
    assert_eq!(
        reply.deliverable_outcome,
        Some(expected_outcome),
        "{reply:?}"
    );
    let artifact_id = reply.artifact_id.expect("artifact id");

    let expected_connections = match expected_outcome {
        DeliverableOutcome::Pending => {
            assert!(
                support::eventually(
                    || stored(&home, task_id)
                        .deliverable_artifacts
                        .iter()
                        .any(|artifact| {
                            artifact.artifact_id == artifact_id && artifact.confirmed
                        }),
                    Duration::from_secs(10)
                )
                .await,
                "the retained intent was not retried and confirmed under B"
            );
            vec![Some("conn_stub".to_owned()), Some("conn_b".to_owned())]
        }
        DeliverableOutcome::Rejected => {
            assert!(
                stored(&home, task_id).deliverable_artifacts.is_empty(),
                "a permanent conflict discards the local intent"
            );
            vec![Some("conn_stub".to_owned())]
        }
        DeliverableOutcome::Confirmed => unreachable!("a 409 cannot confirm"),
    };
    assert_eq!(
        hub.artifact_connections(),
        expected_connections,
        "the stale response keeps the intent for B and retries exactly once; a permanent 409 must not retry"
    );

    // More than two poll intervals: the stale case is settled after its B confirmation, and
    // the permanent cases have no intent left to retry. Neither may drop B.
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    assert_eq!(
        hub.connection_count(),
        2,
        "the delayed response must not disconnect the replacement session B"
    );
    assert_eq!(
        hub.artifact_attempts(),
        expected_attempts,
        "exact Artifact PUT count"
    );
    assert_eq!(
        hub.artifact_connections(),
        expected_connections,
        "no Artifact PUT may appear on a superseded or wrong session after settle"
    );
    let staged = home
        .worker_tasks_dir()
        .join(task_id)
        .join("artifacts")
        .join(&artifact_id);
    assert!(
        !staged.exists(),
        "the settled intent releases its staged copy"
    );

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_delayed_stale_409_after_b_wins_retains_the_intent_for_b() {
    delayed_artifact_409(
        "3M6R8T2V4W9X7Y5Z",
        DelayedArtifactReply::StaleWrite,
        DeliverableOutcome::Pending,
        2,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_delayed_domain_conflict_409_after_b_wins_discards_without_retrying() {
    delayed_artifact_409(
        "4N7S9T3W5X8Y6Z2A",
        DelayedArtifactReply::Conflict,
        DeliverableOutcome::Rejected,
        1,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_delayed_malformed_409_after_b_wins_discards_without_retrying() {
    delayed_artifact_409(
        "5P8T2V4W6Y9Z3A7B",
        DelayedArtifactReply::Malformed,
        DeliverableOutcome::Rejected,
        1,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn commands_capture_the_open_round_and_keep_it_across_retry_and_restart() {
    let mut hub = support::start_with_deliverable_mode(DeliverableMode::Success).await;
    let (_directory, home) = support::temp_home();
    let id = "D1A2B3C4E5F6G7H8";
    let dir = task_dir(&home, id);
    let mut record = LocalTaskRecord::new(
        TaskId::new(id).unwrap(),
        SlotId::new("slot-1"),
        ExecutorKind::Process,
        dir,
    );
    record.rounds.push(LocalRound::new(1, 1));
    TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .register_if_absent(record)
        .expect("seed record");
    let (worker, shutdown) = start_worker(&mut hub, &home, true).await;
    let socket = home.worker_control_socket();
    let source = source_file(&home, "rounded.txt", b"round one bytes");

    let added = command(&socket, &artifact_add(id, &source));
    assert_eq!(
        added.deliverable_outcome,
        Some(DeliverableOutcome::Confirmed)
    );
    let artifact_id = added.artifact_id.expect("artifact id");
    let linked = command(&socket, &link_add(id));
    assert_eq!(
        linked.deliverable_outcome,
        Some(DeliverableOutcome::Confirmed)
    );
    let link_id = linked.link_id.expect("link id");

    // The acceptance-time Round is persisted in the durable pending intent and survives
    // a Worker restart.
    let stored_record = stored(&home, id);
    let artifact = stored_record
        .deliverable_artifacts
        .iter()
        .find(|artifact| artifact.artifact_id == artifact_id)
        .expect("artifact intent");
    assert_eq!(artifact.source_round_number, Some(1));
    let link = stored_record
        .deliverable_links
        .iter()
        .find(|link| link.link_id == link_id)
        .expect("link intent");
    assert_eq!(link.source_round_number, Some(1));
    support::stop_worker(worker, shutdown).await;

    let reloaded = TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .get(&TaskId::new(id).unwrap())
        .expect("record");
    let artifact = reloaded
        .deliverable_artifacts
        .iter()
        .find(|artifact| artifact.artifact_id == artifact_id)
        .expect("reloaded artifact intent");
    assert_eq!(artifact.source_round_number, Some(1));
    let link = reloaded
        .deliverable_links
        .iter()
        .find(|link| link.link_id == link_id)
        .expect("reloaded link intent");
    assert_eq!(link.source_round_number, Some(1));
}
