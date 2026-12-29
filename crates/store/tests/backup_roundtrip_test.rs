//! End-to-end backup/restore coverage for persisted Hub state, manifest integrity, and
//! rejection of tampered archives before the restore target changes.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use protocol::{
    ensure_private_dir, inbox_answer_request_id, sha256_hex, write_private_file_atomic,
    AnswerMessageRequest, ArchiveMetadata, ArtifactRegistrationRequest, ControlOperation,
    ControlOutcome, CreateMessageRequest, CreateSpaceMessageRequest, CreateSpaceRequest,
    InboxChoice, InboxDecision, InboxResponder, InstanceLock, PutRoleRequest, PutSpaceGrantRequest,
    RoleName, RoundEndReason, ScheduleId, SpaceAccessLevel, SpaceId, TaskControlReply,
    TaskDefinition, TaskId, TaskStatus, WorkerId,
};
use rusqlite::Connection;
use store::access::Coordinator;
use store::backup::create_backup;
use store::chat::SpaceMessagePreparation;
use store::deliverable::VerifiedArtifact;
use store::inbox::AnswerPreparation;
use store::restore::{restore_backup, RestoreError};
use store::HubStore;

#[path = "common/mod.rs"]
mod common;

use common::archive::gzip;
use common::rounds::{begin_first, progress, result, settle_idle};
use common::task::claim;
use common::worker::enrolled;
use common::T0;

const SPACE_ID: &str = "backup-roundtrip";
const ROLE_NAME: &str = "restore-reviewer";
const ARTIFACT_ID: &str = "art_roundtrip";
const CHAT_KEY: &str = "space-chat";
const DECISION_KEY: &str = "inbox-decision";
const ANSWER_KEY: &str = "inbox-answer";

struct SeededHub {
    task_id: TaskId,
    worker_id: WorkerId,
    role_name: RoleName,
    schedule_id: ScheduleId,
    space_id: SpaceId,
    chat_message_id: String,
    decision_message_id: String,
    artifact_bytes: Vec<u8>,
    archive_bytes: Vec<u8>,
}

fn new_target(root: &Path, name: &str) -> PathBuf {
    let target = root.join(name);
    ensure_private_dir(&target).unwrap();
    target
}

fn mode(path: &Path) -> u32 {
    std::fs::symlink_metadata(path)
        .unwrap()
        .permissions()
        .mode()
        & 0o777
}

fn assert_only_lock(target: &Path) {
    let names: Vec<_> = std::fs::read_dir(target)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(
        names.iter().all(|name| name == "hub.lock"),
        "unexpected target entries: {names:?}"
    );
}

fn stage_artifact(root: &Path, bytes: &[u8]) -> VerifiedArtifact {
    ensure_private_dir(root).unwrap();
    let mut file = tempfile::NamedTempFile::new_in(root).unwrap();
    file.write_all(bytes).unwrap();
    VerifiedArtifact::verify(
        file.into_temp_path(),
        ArtifactRegistrationRequest {
            name: "restore-proof.bin".into(),
            media_type: Some("application/octet-stream".into()),
            size_bytes: bytes.len() as u64,
            sha256: sha256_hex(bytes),
            source_round_number: Some(1),
        },
    )
    .unwrap()
}

async fn seed_hub(hub_dir: &Path) -> SeededHub {
    ensure_private_dir(hub_dir).unwrap();
    write_private_file_atomic(
        &hub_dir.join("hub.yaml"),
        b"bindAddr: 127.0.0.1:4140\nuiEnabled: false\n",
    )
    .unwrap();
    let store = HubStore::open(&hub_dir.join("hub.sqlite")).unwrap();
    let (worker_id, credential) = enrolled(&store).await;
    let admin = Coordinator::admin();

    let space_id = SpaceId::new(SPACE_ID);
    store
        .create_space(
            CreateSpaceRequest {
                id: space_id.clone(),
                name: "Backup Roundtrip".into(),
            },
            T0,
        )
        .await
        .unwrap();
    store
        .put_space_grant(
            space_id.clone(),
            worker_id.clone(),
            PutSpaceGrantRequest {
                level: SpaceAccessLevel::Collaborate,
            },
            T0,
        )
        .await
        .unwrap();

    let role_name = RoleName::new(ROLE_NAME).unwrap();
    let role_request: PutRoleRequest = serde_json::from_value(serde_json::json!({
        "description": "Verifies restored Hub state",
        "spaceId": SPACE_ID,
        "tags": ["restore", "integrity"],
        "routing": {"preferredExecutorKind": "claude"},
        "execution": {"completionPolicy": "manual"}
    }))
    .unwrap();
    store
        .put_role(role_name.clone(), role_request, T0 + 1)
        .await
        .unwrap();

    let schedule_request = serde_json::from_value(serde_json::json!({
        "name": "nightly restore verification",
        "definition": {
            "title": "Scheduled restore verification",
            "prompt": "verify the restored Hub",
            "spaceId": SPACE_ID
        },
        "nextTriggerAtMs": T0 + 3_600_000,
        "repeatEverySeconds": 3_600
    }))
    .unwrap();
    let (schedule, _) = store
        .create_schedule(
            "schedule-key".into(),
            schedule_request,
            admin.clone(),
            T0 + 2,
        )
        .await
        .unwrap();

    let chat_request = CreateSpaceMessageRequest {
        markdown: "Space Chat survives backup and restore".into(),
        from_task_id: None,
        decision: None,
    };
    let chat_plan = match store
        .space_message_preflight(
            CHAT_KEY.into(),
            admin.clone(),
            space_id.clone(),
            chat_request,
        )
        .await
        .unwrap()
    {
        SpaceMessagePreparation::Ready(plan) => plan,
        SpaceMessagePreparation::Replay(message) => {
            panic!("unexpected replay for {}", message.id)
        }
    };
    let (chat_message, _, _) = store
        .space_message_record(
            CHAT_KEY.into(),
            admin.clone(),
            chat_plan,
            Vec::new(),
            T0 + 3,
        )
        .await
        .unwrap();

    let definition: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Backup roundtrip task",
        "prompt": "preserve every persisted detail",
        "spaceId": SPACE_ID,
        "role": ROLE_NAME,
        "tags": ["backup", "roundtrip"]
    }))
    .unwrap();
    let task_id = store
        .create_task("task-key".into(), definition, admin.clone(), T0 + 4)
        .await
        .unwrap()
        .0
        .id;
    store
        .claim_task(worker_id.clone(), claim(&task_id), T0 + 5)
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker_id.clone(),
            task_id.clone(),
            begin_first(T0 + 6),
            T0 + 6,
        )
        .await
        .unwrap();
    store
        .record_progress(
            worker_id.clone(),
            task_id.clone(),
            progress(T0 + 7, "Preserve rounds and messages"),
            T0 + 7,
        )
        .await
        .unwrap();
    let round_result = serde_json::from_value(serde_json::json!({
        "observedAtMs": T0 + 8,
        "text": "Round result survives restore"
    }))
    .unwrap();
    store
        .record_round_result(worker_id.clone(), task_id.clone(), 1, round_result, T0 + 8)
        .await
        .unwrap();
    store
        .record_result(
            worker_id.clone(),
            task_id.clone(),
            result(T0 + 9, Some("# Task result survives restore")),
            T0 + 9,
        )
        .await
        .unwrap();

    let artifact_bytes = b"exact artifact bytes for backup integrity\n".to_vec();
    let artifacts_root = hub_dir.join("artifacts");
    store
        .publish_artifact(
            artifacts_root,
            worker_id.clone(),
            task_id.clone(),
            ARTIFACT_ID.into(),
            stage_artifact(&hub_dir.join("artifacts"), &artifact_bytes),
            T0 + 10,
        )
        .await
        .unwrap();

    let archive_bytes = b"deterministic harness stdout\nsecond line\n".to_vec();
    let archive = store::archive::VerifiedArchive::verify(
        gzip(&archive_bytes),
        ArchiveMetadata {
            raw_length: archive_bytes.len() as u64,
            raw_sha256: sha256_hex(&archive_bytes),
        },
    )
    .unwrap();
    store
        .publish_archive(worker_id.clone(), task_id.clone(), archive, T0 + 11)
        .await
        .unwrap();

    let worker_caller = Coordinator::worker(worker_id.clone(), &credential);
    let (decision_message, _, _) = store
        .inbox_create(
            DECISION_KEY.into(),
            worker_caller,
            CreateMessageRequest {
                markdown: "Choose how restore should proceed".into(),
                task_id: task_id.clone(),
                decision: Some(InboxDecision {
                    choices: vec![
                        InboxChoice {
                            id: "approve".into(),
                            label: "Approve".into(),
                        },
                        InboxChoice {
                            id: "reject".into(),
                            label: "Reject".into(),
                        },
                    ],
                }),
            },
            T0 + 12,
        )
        .await
        .unwrap();
    let answer_request = AnswerMessageRequest {
        choice_id: Some("approve".into()),
        text: None,
    };
    let AnswerPreparation::Ready(answer) = store
        .inbox_answer_preflight(
            ANSWER_KEY.into(),
            admin.clone(),
            decision_message.id.clone(),
            answer_request.clone(),
        )
        .await
        .unwrap()
    else {
        panic!("unexpected inbox answer replay")
    };
    store
        .inbox_answer_record(
            ANSWER_KEY.into(),
            store::inbox::AnswerCommit {
                caller_scope: admin.idempotency_caller().to_owned(),
                responder: answer.responder,
            },
            decision_message.id.clone(),
            answer_request,
            TaskControlReply {
                task_id: task_id.clone(),
                request_id: inbox_answer_request_id(&decision_message.id),
                operation: ControlOperation::Append,
                outcome: ControlOutcome::Accepted,
                reason: None,
                round_number: None,
                starts_round: false,
            },
            T0 + 13,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker_id.clone(),
            task_id.clone(),
            settle_idle(2, 1, T0 + 14),
            T0 + 14,
        )
        .await
        .unwrap();
    drop(store);

    SeededHub {
        task_id,
        worker_id,
        role_name,
        schedule_id: schedule.id,
        space_id,
        chat_message_id: chat_message.id,
        decision_message_id: decision_message.id,
        artifact_bytes,
        archive_bytes,
    }
}

fn read_entries(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let decoder = GzDecoder::new(std::fs::File::open(path).unwrap());
    let mut archive = tar::Archive::new(decoder);
    let mut entries = BTreeMap::new();
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let name = entry.path().unwrap().to_string_lossy().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        assert!(
            entries.insert(name, bytes).is_none(),
            "duplicate archive entry"
        );
    }
    entries
}

fn write_entries(path: &Path, entries: &BTreeMap<String, Vec<u8>>) {
    let file = std::fs::File::create(path).unwrap();
    let encoder = GzEncoder::new(file, Compression::default());
    let mut builder = tar::Builder::new(encoder);
    for (name, bytes) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o600);
        header.set_mtime(0);
        let name_bytes = name.as_bytes();
        assert!(name_bytes.len() < 100);
        let gnu = header.as_gnu_mut().unwrap();
        gnu.name[..name_bytes.len()].copy_from_slice(name_bytes);
        header.set_cksum();
        builder.append(&header, bytes.as_slice()).unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap();
}

#[tokio::test]
async fn backup_restore_roundtrip_preserves_domain_state_and_verified_files() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = root.path().join("hub");
    let seeded = seed_hub(&hub_dir).await;
    let backup = root.path().join("hub-backup.tar.gz");
    let summary = create_backup(&hub_dir, &backup, T0 + 20).unwrap();

    let backup_bytes = std::fs::read(&backup).unwrap();
    assert_eq!(summary.files, 4);
    assert_eq!(summary.bytes, backup_bytes.len() as u64);
    assert_eq!(summary.sha256, sha256_hex(&backup_bytes));

    let entries = read_entries(&backup);
    let expected_paths = BTreeMap::from([
        (
            format!("archives/{}.gz", seeded.task_id.as_str()),
            gzip(&seeded.archive_bytes),
        ),
        (
            format!("artifacts/{}/{ARTIFACT_ID}", seeded.task_id.as_str()),
            seeded.artifact_bytes.clone(),
        ),
        (
            "hub.sqlite".into(),
            entries.get("hub.sqlite").unwrap().clone(),
        ),
        (
            "hub.yaml".into(),
            b"bindAddr: 127.0.0.1:4140\nuiEnabled: false\n".to_vec(),
        ),
    ]);
    assert_eq!(
        entries
            .keys()
            .filter(|path| path.as_str() != "manifest.json")
            .cloned()
            .collect::<Vec<_>>(),
        expected_paths.keys().cloned().collect::<Vec<_>>()
    );
    assert!(entries.contains_key("manifest.json"));
    assert!(!entries.contains_key("mcp-events.key"));

    let manifest: serde_json::Value = serde_json::from_slice(&entries["manifest.json"]).unwrap();
    assert_eq!(manifest["formatVersion"], 1);
    assert_eq!(manifest["createdAtMs"], T0 + 20);
    assert_eq!(manifest["excluded"][0], "admin.sock");
    assert_eq!(manifest["excluded"][1], "hub.lock");
    assert_eq!(manifest["excluded"][2], "mcp-events.key");
    let manifest_files = manifest["files"].as_array().unwrap();
    assert_eq!(manifest_files.len(), 4);
    for file in manifest_files {
        let path = file["path"].as_str().unwrap();
        let bytes = entries
            .get(path)
            .unwrap_or_else(|| panic!("missing {path}"));
        assert_eq!(file["sizeBytes"], bytes.len() as u64, "{path}");
        assert_eq!(file["sha256"], sha256_hex(bytes), "{path}");
    }

    let target = new_target(root.path(), "restored-hub");
    let restored = restore_backup(&backup, &target, false).unwrap();
    assert_eq!(restored.files, 4);
    assert_eq!(mode(&target), 0o700);
    assert_eq!(mode(&target.join("hub.sqlite")), 0o600);
    assert_eq!(mode(&target.join("hub.yaml")), 0o600);
    assert_eq!(mode(&target.join("archives")), 0o700);
    assert_eq!(mode(&target.join("artifacts")), 0o700);
    assert_eq!(
        mode(&target.join("artifacts").join(seeded.task_id.as_str())),
        0o700
    );
    assert!(target.join("hub.lock").is_file());
    assert!(!target.join("manifest.json").exists());
    drop(InstanceLock::acquire(&target.join("hub.lock")).expect("restored lock is usable"));

    let connection = Connection::open(target.join("hub.sqlite")).unwrap();
    let integrity: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    let journal: String = connection
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert_eq!(journal.to_ascii_lowercase(), "wal");
    drop(connection);

    let store = HubStore::open(&target.join("hub.sqlite")).unwrap();
    let admin = Coordinator::admin();
    assert!(store
        .list_spaces()
        .await
        .unwrap()
        .spaces
        .iter()
        .any(|space| space.id == seeded.space_id && space.name == "Backup Roundtrip"));

    let role = store.get_role(seeded.role_name.clone()).await.unwrap();
    assert_eq!(role.description, "Verifies restored Hub state");
    assert_eq!(role.space_id.as_ref(), Some(&seeded.space_id));
    assert_eq!(role.tags, vec!["restore", "integrity"]);
    assert_eq!(role.created_at_ms, T0 + 1);
    assert!(store
        .list_roles()
        .await
        .unwrap()
        .roles
        .iter()
        .any(|listed| listed.name == seeded.role_name));

    let schedule = store
        .get_schedule(seeded.schedule_id.clone(), admin.clone())
        .await
        .unwrap();
    assert_eq!(schedule.name, "nightly restore verification");
    assert_eq!(schedule.next_trigger_at_ms, Some(T0 + 3_600_000));
    assert_eq!(schedule.repeat_every_seconds, Some(3_600));
    assert_eq!(schedule.created_at_ms, T0 + 2);
    assert!(store
        .list_schedules(admin.clone())
        .await
        .unwrap()
        .schedules
        .iter()
        .any(|listed| listed.id == seeded.schedule_id));

    let task = store.get_task(seeded.task_id.clone()).await.unwrap();
    assert_eq!(task.status, TaskStatus::Idle);
    assert_eq!(task.task.title, "Backup roundtrip task");
    assert_eq!(task.task.prompt, "preserve every persisted detail");
    assert_eq!(task.task.space_id, seeded.space_id);
    assert_eq!(task.task.role.as_ref(), Some(&seeded.role_name));
    assert_eq!(task.claimed_worker_id.as_ref(), Some(&seeded.worker_id));
    assert_eq!(
        task.deliverable
            .result
            .as_ref()
            .map(|result| result.markdown.as_str()),
        Some("# Task result survives restore")
    );
    assert_eq!(task.deliverable.artifacts.len(), 1);
    assert_eq!(task.deliverable.artifacts[0].name, "restore-proof.bin");
    assert_eq!(
        task.deliverable.artifacts[0].size_bytes,
        seeded.artifact_bytes.len() as u64
    );
    assert_eq!(
        task.deliverable.artifacts[0].sha256,
        sha256_hex(&seeded.artifact_bytes)
    );

    let round = store.task_round(seeded.task_id.clone(), 1).await.unwrap();
    assert_eq!(round.summary.number, 1);
    assert_eq!(round.summary.ended_at_ms, Some(T0 + 14));
    assert_eq!(round.summary.reason, Some(RoundEndReason::Idle));
    assert_eq!(round.summary.completed_steps, 0);
    assert_eq!(round.summary.known_steps, 1);
    assert!(round.summary.has_result);
    assert_eq!(
        round.progress.as_ref().map(|steps| steps[0].title.as_str()),
        Some("Preserve rounds and messages")
    );
    assert_eq!(
        round.result.as_deref(),
        Some("Round result survives restore")
    );

    let mut artifact = store
        .read_artifact(
            target.join("artifacts"),
            seeded.task_id.clone(),
            ARTIFACT_ID.into(),
        )
        .await
        .unwrap()
        .expect("confirmed artifact survives restore");
    assert_eq!(artifact.name, "restore-proof.bin");
    assert_eq!(artifact.size_bytes, seeded.artifact_bytes.len() as u64);
    assert_eq!(artifact.sha256, sha256_hex(&seeded.artifact_bytes));
    let mut artifact_bytes = Vec::new();
    artifact.file.read_to_end(&mut artifact_bytes).unwrap();
    assert_eq!(artifact_bytes, seeded.artifact_bytes);

    let archive = store
        .read_archive(seeded.task_id.clone())
        .await
        .unwrap()
        .expect("confirmed archive survives restore");
    assert_eq!(archive.raw_length, seeded.archive_bytes.len() as u64);
    assert_eq!(archive.raw_sha256, sha256_hex(&seeded.archive_bytes));
    assert_eq!(archive.bytes, seeded.archive_bytes);

    let chat = store
        .space_message_list(admin.clone(), seeded.space_id.clone(), 20, None)
        .await
        .unwrap();
    let chat_message = chat
        .messages
        .iter()
        .find(|message| message.id == seeded.chat_message_id)
        .expect("Space Chat message survives restore");
    assert_eq!(
        chat_message.markdown,
        "Space Chat survives backup and restore"
    );
    assert_eq!(chat_message.created_at_ms, T0 + 3);

    let inbox = store.inbox_list(admin, 20, None).await.unwrap();
    let decision = inbox
        .messages
        .iter()
        .find(|message| message.id == seeded.decision_message_id)
        .expect("Inbox decision survives restore");
    assert_eq!(decision.task_id, seeded.task_id);
    assert_eq!(decision.sender_worker_id, seeded.worker_id);
    assert_eq!(
        decision
            .decision
            .as_ref()
            .unwrap()
            .choices
            .iter()
            .map(|choice| (choice.id.as_str(), choice.label.as_str()))
            .collect::<Vec<_>>(),
        vec![("approve", "Approve"), ("reject", "Reject")]
    );
    let answer = decision
        .answer
        .as_ref()
        .expect("durable answer survives restore");
    assert_eq!(answer.choice_id.as_deref(), Some("approve"));
    assert_eq!(answer.answered_by, InboxResponder::Admin);
    assert_eq!(answer.answered_at_ms, T0 + 13);
    assert_eq!(answer.append_result.outcome, ControlOutcome::Accepted);
}

#[tokio::test]
async fn restore_rejects_manifest_digest_mismatch_for_every_archived_file() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = root.path().join("hub");
    let seeded = seed_hub(&hub_dir).await;
    let backup = root.path().join("hub-backup.tar.gz");
    create_backup(&hub_dir, &backup, T0 + 20).unwrap();

    let entries = read_entries(&backup);
    let manifest: serde_json::Value = serde_json::from_slice(&entries["manifest.json"]).unwrap();
    let paths: Vec<String> = manifest["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        paths,
        vec![
            format!("archives/{}.gz", seeded.task_id.as_str()),
            format!("artifacts/{}/{ARTIFACT_ID}", seeded.task_id.as_str()),
            "hub.sqlite".into(),
            "hub.yaml".into(),
        ]
    );

    for (index, path) in paths.into_iter().enumerate() {
        let mut corrupted = entries.clone();
        let bytes = corrupted.get_mut(&path).unwrap();
        assert!(!bytes.is_empty(), "{path}");
        bytes[0] ^= 0xff;
        let corrupted_backup = root.path().join(format!("digest-mismatch-{index}.tar.gz"));
        write_entries(&corrupted_backup, &corrupted);

        let target = new_target(root.path(), &format!("target-{index}"));
        let error = restore_backup(&corrupted_backup, &target, false).unwrap_err();
        assert!(
            matches!(&error, RestoreError::DigestMismatch(actual) if actual == &path),
            "{path}: {error:?}"
        );
        assert_only_lock(&target);
        assert!(!target.join("hub.sqlite").exists());
    }
}
