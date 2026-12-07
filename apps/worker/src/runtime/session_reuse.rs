//! Resolve a claim's authorized Session preference into a concrete start plan and serialize
//! admission to one native Session (`harness-integration.md#native-sessions`).
//!
//! The Hub delivers `sessionReuse` only for an authorized source. This module decides what
//! the Worker does with it: which Harnesses restore, which start fresh because a Pi Session is
//! bound to another directory, and when a Session is still busy with a locally running
//! execution. Nothing here writes native Session data.

use std::path::{Path, PathBuf};

use myrlet_protocol::{ExecutorKind, TaskId};

use myrlet_worker::{
    resolve_native_session, LocalTaskRecord, PreviousTask, SessionOutcome, SessionRoot,
};

/// What the Worker decided to do with the claim's authorized Session preference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionPlan {
    /// Start a new native Session; nothing to restore.
    Fresh,
    /// Restore the named native Session (Claude/Codex only).
    Restore { session_id: String },
    /// A local start failure: the Session exists but cannot be used, or is still busy.
    Failed { diagnostic: String },
}

/// The complete admission decision for one claimed Task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdmissionPlan {
    pub session: SessionPlan,
    /// The authorized earlier Task the startup prompt may name.
    pub previous_task: Option<PreviousTask>,
}

/// Everything the admission decision needs about one claim.
pub struct ReuseInput<'a> {
    pub kind: ExecutorKind,
    /// The Session root for this Executor, or `None` when it cannot be resolved.
    pub session_root: Option<&'a SessionRoot>,
    /// The authorized Session ID and its source Task, both from the claim's `sessionReuse`.
    pub session_reuse: Option<(&'a str, &'a TaskId)>,
    pub task_id: &'a TaskId,
    pub task_dir: &'a Path,
    /// This Worker's `worker/tasks/` root.
    pub tasks_dir: &'a Path,
    /// Whether a live local execution still holds the Session.
    pub busy: bool,
}

/// Resolve one claim's admission plan.
///
/// - No authorized reuse: [`SessionPlan::Fresh`] with no previous-Task section.
/// - `NotFound`: Fresh (a confirmed absence is not a failure), and the authorized previous
///   Task is still named so the Harness can reason about the same work.
/// - `Found`: Claude/Codex Restore; Pi is always Fresh with the previous-Task section because
///   a Pi Session is bound to its original directory.
/// - `Inaccessible`, `Corrupted`, or a busy Session (Claude/Codex): a start failure.
pub fn plan_admission(input: ReuseInput<'_>) -> AdmissionPlan {
    let ReuseInput {
        kind,
        session_root,
        session_reuse,
        task_id,
        task_dir,
        tasks_dir,
        busy,
    } = input;
    let Some((session_id, source_task_id)) = session_reuse else {
        return AdmissionPlan {
            session: SessionPlan::Fresh,
            previous_task: None,
        };
    };
    let previous_task = Some(PreviousTask {
        task_id: source_task_id.clone(),
        task_dir: previous_task_dir(tasks_dir, source_task_id),
    });
    // Pi never touches the preferred Session (it always starts fresh), so another Pi
    // execution still holding it is no reason to fail this start. It also never gets the
    // source directory while that source is busy: another Harness must not modify a live
    // Task's working directory.
    if busy && kind == ExecutorKind::Pi {
        return AdmissionPlan {
            session: SessionPlan::Fresh,
            previous_task: Some(PreviousTask {
                task_id: source_task_id.clone(),
                task_dir: None,
            }),
        };
    }
    if busy {
        return AdmissionPlan {
            session: SessionPlan::Failed {
                diagnostic: format!(
                    "native Session {session_id} is still in use by a locally running execution"
                ),
            },
            previous_task,
        };
    }
    // Pi never restores across directories (a session CWD always differs: every Task has a
    // new directory). Claude and Codex restore into the new Task directory.
    if kind == ExecutorKind::Pi {
        // Still resolve to surface NotFound vs. a real read problem in the local diagnostic,
        // but a found Pi session can never be restored here.
        if let Some(root) = session_root {
            if let SessionOutcome::Inaccessible { detail } =
                resolve_native_session(kind, root, session_id, task_dir)
            {
                tracing::debug!(%task_id, %session_id, %detail, "Pi Session lookup was unreadable");
            }
        }
        return AdmissionPlan {
            session: SessionPlan::Fresh,
            previous_task,
        };
    }
    let outcome = match session_root {
        Some(root) => resolve_native_session(kind, root, session_id, task_dir),
        // Without a resolvable root the Session cannot be looked up at all, which is not a
        // confirmed absence: silently starting fresh would drop the requested context.
        None => SessionOutcome::Inaccessible {
            detail: "no native Session root could be resolved".to_owned(),
        },
    };
    let session = match outcome {
        SessionOutcome::Found => SessionPlan::Restore {
            session_id: session_id.to_owned(),
        },
        SessionOutcome::NotFound => SessionPlan::Fresh,
        SessionOutcome::IncompatibleCwd { session_cwd } => SessionPlan::Failed {
            diagnostic: format!(
                "native Session {session_id} is bound to another working directory{}",
                session_cwd
                    .map(|cwd| format!(": {cwd}"))
                    .unwrap_or_default()
            ),
        },
        SessionOutcome::Inaccessible { detail } => SessionPlan::Failed {
            diagnostic: format!("native Session {session_id} is unreadable: {detail}"),
        },
        SessionOutcome::Corrupted { detail } => SessionPlan::Failed {
            diagnostic: format!("native Session {session_id} is corrupted: {detail}"),
        },
    };
    AdmissionPlan {
        session,
        previous_task,
    }
}

/// Whether any *other* locally retained execution of the same Executor kind may still hold
/// `session_id`.
///
/// An earlier Task's terminal status is not enough: only the observed end of its execution
/// (`group_observed_gone` or an acknowledged Finish) proves the Session is free. Both a
/// restored Session (recorded before launch) and a fresh Session (recorded once its ID appears
/// in Activity run facts) count.
pub fn session_is_busy(
    tasks: &[LocalTaskRecord],
    task_id: &TaskId,
    kind: ExecutorKind,
    session_id: &str,
) -> bool {
    tasks.iter().any(|record| {
        record.task_id != *task_id
            && record.executor_kind == kind
            && record.native_session_id.as_deref() == Some(session_id)
            && record.occupies_slot()
    })
}

/// The actual execution user's home directory, for expanding a `~/…` `sessionDir` and for
/// native default Session roots. It is the account the Worker runs as (`HOME`), never the
/// Task CWD.
pub fn execution_home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
}

/// The source Task's local directory, only while it still exists as a real directory under
/// this Worker's tasks root (never via a symlink).
fn previous_task_dir(tasks_dir: &Path, task_id: &TaskId) -> Option<PathBuf> {
    if !task_id.is_valid_segment() {
        return None;
    }
    let dir = tasks_dir.join(task_id.as_str());
    let metadata = std::fs::symlink_metadata(&dir).ok()?;
    (!metadata.file_type().is_symlink() && metadata.is_dir()).then_some(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use myrlet_protocol::{ExecutorKind, SlotId, TaskId};
    use std::fs;

    fn record(task: &str, kind: ExecutorKind, session: Option<&str>) -> LocalTaskRecord {
        let mut record = LocalTaskRecord::new(
            TaskId::new(task),
            SlotId::new("slot-1"),
            kind,
            PathBuf::from("/tmp/task"),
        );
        record.native_session_id = session.map(str::to_owned);
        record
    }

    #[test]
    fn a_session_held_by_a_live_execution_is_busy_until_observed_ended() {
        let task_id = TaskId::new("task_new");
        let mut live = record("task_live", ExecutorKind::Claude, Some("sess_1"));
        let records = vec![live.clone()];
        assert!(session_is_busy(
            &records,
            &task_id,
            ExecutorKind::Claude,
            "sess_1"
        ));

        // A different Executor kind or Task ID does not block.
        assert!(!session_is_busy(
            &records,
            &task_id,
            ExecutorKind::Codex,
            "sess_1"
        ));
        assert!(!session_is_busy(
            &records,
            &TaskId::new("task_live"),
            ExecutorKind::Claude,
            "sess_1"
        ));

        // Only the observed end of the execution frees the Session, not an owed Finish.
        live.mark_finish_pending();
        let records = vec![live.clone()];
        assert!(session_is_busy(
            &records,
            &task_id,
            ExecutorKind::Claude,
            "sess_1"
        ));
        live.group_observed_gone = true;
        let records = vec![live];
        assert!(!session_is_busy(
            &records,
            &task_id,
            ExecutorKind::Claude,
            "sess_1"
        ));
    }

    #[test]
    fn no_authorized_reuse_starts_fresh_without_a_previous_task() {
        let plan = plan_admission(ReuseInput {
            kind: ExecutorKind::Claude,
            session_root: None,
            session_reuse: None,
            task_id: &TaskId::new("task_new"),
            task_dir: Path::new("/tmp/new"),
            tasks_dir: Path::new("/tmp/tasks"),
            busy: false,
        });
        assert_eq!(plan.session, SessionPlan::Fresh);
        assert!(plan.previous_task.is_none());
    }

    #[test]
    fn claude_and_codex_restore_a_found_session_but_pi_never_does() {
        let temp = tempfile::tempdir().unwrap();
        let root_path = temp.path().join("root");
        let id = "01a24ec8-abc123";
        fs::create_dir_all(&root_path).unwrap();
        fs::write(
            root_path.join(format!("{id}.jsonl")),
            format!("{{\"type\":\"queue-operation\",\"sessionId\":\"{id}\"}}\n"),
        )
        .unwrap();
        let root = SessionRoot {
            path: root_path.clone(),
        };
        let source = TaskId::new("task_old");
        let plan = plan_admission(ReuseInput {
            kind: ExecutorKind::Claude,
            session_root: Some(&root),
            session_reuse: Some((id, &source)),
            task_id: &TaskId::new("task_new"),
            task_dir: &tmp_task_dir(temp.path()),
            tasks_dir: temp.path(),
            busy: false,
        });
        assert_eq!(
            plan.session,
            SessionPlan::Restore {
                session_id: id.into()
            }
        );
        assert_eq!(
            plan.previous_task,
            Some(PreviousTask {
                task_id: source.clone(),
                task_dir: None,
            })
        );

        // Pi resolves to Fresh even for a found session bound to another directory.
        let plan = plan_admission(ReuseInput {
            kind: ExecutorKind::Pi,
            session_root: Some(&root),
            session_reuse: Some((id, &source)),
            task_id: &TaskId::new("task_new"),
            task_dir: &tmp_task_dir(temp.path()),
            tasks_dir: temp.path(),
            busy: false,
        });
        assert_eq!(plan.session, SessionPlan::Fresh);
        assert!(plan.previous_task.is_some());
    }

    #[test]
    fn an_absent_session_is_fresh_not_a_failure() {
        let temp = tempfile::tempdir().unwrap();
        let root = SessionRoot {
            path: temp.path().join("missing"),
        };
        let source = TaskId::new("task_old");
        let plan = plan_admission(ReuseInput {
            kind: ExecutorKind::Claude,
            session_root: Some(&root),
            session_reuse: Some(("01a24ec8-absent", &source)),
            task_id: &TaskId::new("task_new"),
            task_dir: &tmp_task_dir(temp.path()),
            tasks_dir: temp.path(),
            busy: false,
        });
        assert_eq!(plan.session, SessionPlan::Fresh);
        assert!(plan.previous_task.is_some());
    }

    #[test]
    fn an_unresolvable_session_root_is_a_start_failure_not_a_fresh_start() {
        let temp = tempfile::tempdir().unwrap();
        let source = TaskId::new("task_old");
        for kind in [ExecutorKind::Claude, ExecutorKind::Codex] {
            let plan = plan_admission(ReuseInput {
                kind,
                session_root: None,
                session_reuse: Some(("01a24ec8-rootless", &source)),
                task_id: &TaskId::new("task_new"),
                task_dir: &tmp_task_dir(temp.path()),
                tasks_dir: temp.path(),
                busy: false,
            });
            assert!(
                matches!(&plan.session, SessionPlan::Failed { diagnostic } if diagnostic.contains("unreadable")),
                "{kind:?}: {plan:?}"
            );
        }
    }

    #[test]
    fn a_busy_session_is_a_local_start_failure() {
        let temp = tempfile::tempdir().unwrap();
        let source = TaskId::new("task_old");
        let plan = plan_admission(ReuseInput {
            kind: ExecutorKind::Claude,
            session_root: None,
            session_reuse: Some(("01a24ec8-busy", &source)),
            task_id: &TaskId::new("task_new"),
            task_dir: &tmp_task_dir(temp.path()),
            tasks_dir: temp.path(),
            busy: true,
        });
        assert!(matches!(plan.session, SessionPlan::Failed { .. }));
    }

    #[test]
    fn a_busy_pi_session_still_starts_fresh_because_pi_never_restores_it() {
        let temp = tempfile::tempdir().unwrap();
        let source = TaskId::new("task_old");
        let plan = plan_admission(ReuseInput {
            kind: ExecutorKind::Pi,
            session_root: None,
            session_reuse: Some(("01a24ec8-busy", &source)),
            task_id: &TaskId::new("task_new"),
            task_dir: &tmp_task_dir(temp.path()),
            tasks_dir: temp.path(),
            busy: true,
        });
        assert_eq!(plan.session, SessionPlan::Fresh);
        let previous = plan.previous_task.expect("the source Task is named");
        assert_eq!(
            previous.task_dir, None,
            "a busy source never hands its live directory to another Harness"
        );
    }

    #[test]
    fn the_previous_task_directory_is_only_named_while_it_exists() {
        let temp = tempfile::tempdir().unwrap();
        let tasks = temp.path();
        let source = TaskId::new("task_old");
        fs::create_dir_all(tasks.join(source.as_str())).unwrap();
        assert_eq!(
            previous_task_dir(tasks, &source),
            Some(tasks.join(source.as_str()))
        );

        // A symlinked directory is never named.
        fs::remove_dir_all(tasks.join(source.as_str())).unwrap();
        let elsewhere = temp.path().join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, tasks.join(source.as_str())).unwrap();
        assert_eq!(previous_task_dir(tasks, &source), None);

        // A missing directory is not named either.
        fs::remove_file(tasks.join(source.as_str())).unwrap();
        assert_eq!(previous_task_dir(tasks, &source), None);
    }

    fn tmp_task_dir(root: &Path) -> PathBuf {
        let dir = root.join("worker/tasks/task_new");
        fs::create_dir_all(&dir).unwrap();
        dir
    }
}
