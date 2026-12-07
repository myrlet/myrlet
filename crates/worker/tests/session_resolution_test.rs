//! Read-only native Session resolution: exact-ID lookup, bounded walk, and the
//! not-found/inaccessible/corrupted/incompatible-CWD outcomes.

use std::fs;
use std::path::Path;

use myrlet_protocol::ExecutorKind;
use myrlet_worker::{resolve_native_session, SessionOutcome, SessionRoot};

fn session_root(path: &Path) -> SessionRoot {
    SessionRoot {
        path: path.to_path_buf(),
    }
}

fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, text).unwrap();
}

#[test]
fn claude_finds_an_exact_id_and_reports_absence_as_not_found() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let id = "01a24ec8-5108-72c3-b127-dcf5aca3d2ee";
    write(
        &root.join("-Users-fabian-proj").join(format!("{id}.jsonl")),
        &format!("{{\"type\":\"queue-operation\",\"sessionId\":\"{id}\"}}\n"),
    );
    let outcome = resolve_native_session(ExecutorKind::Claude, &session_root(root), id, root);
    assert!(matches!(outcome, SessionOutcome::Found));

    let missing = resolve_native_session(
        ExecutorKind::Claude,
        &session_root(root),
        "no-such-id",
        root,
    );
    assert_eq!(missing, SessionOutcome::NotFound);
}

#[test]
fn claude_skips_a_symlinked_session_file_outside_the_root() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    fs::create_dir_all(&root).unwrap();
    let outside = temp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    let id = "01a24ec8-evil";
    write(
        &outside.join(format!("{id}.jsonl")),
        &format!("{{\"sessionId\":\"{id}\"}}\n"),
    );
    std::os::unix::fs::symlink(
        outside.join(format!("{id}.jsonl")),
        root.join(format!("{id}.jsonl")),
    )
    .unwrap();
    let outcome =
        resolve_native_session(ExecutorKind::Claude, &session_root(&root), id, temp.path());
    assert_eq!(
        outcome,
        SessionOutcome::NotFound,
        "a symlink escaping the root is never a usable Session"
    );
}

#[test]
fn a_header_without_the_requested_id_is_corrupted() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let id = "01a24ec8-wrongid";
    write(
        &root.join(format!("{id}.jsonl")),
        "{\"type\":\"queue-operation\",\"sessionId\":\"another\"}\n",
    );
    let outcome = resolve_native_session(ExecutorKind::Claude, &session_root(root), id, root);
    assert!(matches!(outcome, SessionOutcome::Corrupted { .. }));
}

#[test]
fn an_unparsable_header_is_corrupted() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let id = "01a24ec8-broken";
    write(&root.join(format!("{id}.jsonl")), "not json at all\n");
    let outcome = resolve_native_session(ExecutorKind::Claude, &session_root(root), id, root);
    assert!(matches!(outcome, SessionOutcome::Corrupted { .. }));
}

#[test]
fn an_invalid_id_is_never_used_as_a_path_component() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for bad in ["../escape", "a/b", "-flag", "a b", ""] {
        assert_eq!(
            resolve_native_session(ExecutorKind::Claude, &session_root(root), bad, root),
            SessionOutcome::NotFound
        );
    }
}

#[test]
fn codex_finds_the_rollout_file_by_id_suffix() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let id = "01a24eca-1d18-7780-8271-9931ae71c605";
    write(
        &root
            .join("2026/12/07")
            .join(format!("rollout-2026-12-07T12-36-38-{id}.jsonl")),
        &format!("{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\"}}}}\n"),
    );
    assert!(matches!(
        resolve_native_session(ExecutorKind::Codex, &session_root(root), id, root),
        SessionOutcome::Found
    ));
}

#[test]
fn pi_reports_the_incompatible_cwd_instead_of_finding() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("sessions");
    let task_dir = temp.path().join("worker/tasks/task_new");
    fs::create_dir_all(&task_dir).unwrap();
    let id = "01a18a70-ea27-72ad-ba7a-62ad9b2304d3";
    write(
        &root
            .join("--Users-fabian-old--")
            .join(format!("2026-10-30T01-33-38-215Z_{id}.jsonl")),
        &format!(
            "{{\"type\":\"session\",\"id\":\"{id}\",\"cwd\":\"{}\"}}\n",
            temp.path().join("worker/tasks/task_old").display()
        ),
    );
    let outcome = resolve_native_session(ExecutorKind::Pi, &session_root(&root), id, &task_dir);
    match outcome {
        SessionOutcome::IncompatibleCwd { session_cwd } => {
            assert!(session_cwd.unwrap().contains("task_old"));
        }
        other => panic!("expected IncompatibleCwd, got {other:?}"),
    }
}

#[test]
fn pi_finds_a_session_bound_to_the_same_directory() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("sessions");
    let task_dir = temp.path().join("worker/tasks/task_same");
    fs::create_dir_all(&task_dir).unwrap();
    let id = "01a18a70-samecwd";
    write(
        &root
            .join("--bucket--")
            .join(format!("2026-10-30T01-33-38-215Z_{id}.jsonl")),
        &format!(
            "{{\"type\":\"session\",\"id\":\"{id}\",\"cwd\":\"{}\"}}\n",
            task_dir.display()
        ),
    );
    assert!(matches!(
        resolve_native_session(ExecutorKind::Pi, &session_root(&root), id, &task_dir),
        SessionOutcome::Found
    ));
}

#[test]
fn a_missing_root_is_a_confirmed_absence() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("does-not-exist");
    assert_eq!(
        resolve_native_session(
            ExecutorKind::Claude,
            &session_root(&missing),
            "01a24ec8-absent",
            temp.path()
        ),
        SessionOutcome::NotFound
    );
}

#[test]
fn claude_skips_leading_records_without_a_session_id() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("projects");
    let id = "01a24ec8-lead";
    write(
        &root.join("-tmp-task").join(format!("{id}.jsonl")),
        &format!(
            "{{\"type\":\"summary\",\"summary\":\"x\",\"leafUuid\":\"u1\"}}\n\
             {{\"type\":\"file-history-snapshot\",\"messageId\":\"m1\",\"snapshot\":{{}}}}\n\
             {{\"type\":\"user\",\"sessionId\":\"{id}\"}}\n"
        ),
    );
    let outcome =
        resolve_native_session(ExecutorKind::Claude, &session_root(&root), id, temp.path());
    assert_eq!(outcome, SessionOutcome::Found);

    let other = "01a24ec8-other";
    write(
        &root.join("-tmp-task").join(format!("{other}.jsonl")),
        "{\"type\":\"summary\",\"summary\":\"x\"}\nnot json\n",
    );
    assert!(matches!(
        resolve_native_session(
            ExecutorKind::Claude,
            &session_root(&root),
            other,
            temp.path()
        ),
        SessionOutcome::Corrupted { .. }
    ));
}
