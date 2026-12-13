//! The file names inside one Task directory, defined exactly once.

use std::path::{Path, PathBuf};

/// Paths inside one private `worker/tasks/<taskId>/` directory.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TaskPaths<'a> {
    task_dir: &'a Path,
}

impl<'a> TaskPaths<'a> {
    /// Harness-authored Progress file; the Worker never writes it.
    const PROGRESS: &'static str = "progress.json";
    /// Harness-authored Markdown Result file; the Worker never writes it.
    const RESULT: &'static str = "result.md";
    /// Captured Harness stdout (structured JSONL).
    const EVENTS: &'static str = "events.jsonl";
    /// Captured Harness stderr.
    const STDERR: &'static str = "stderr.log";
    /// Private staging directory for pending Artifact copies.
    const ARTIFACTS: &'static str = "artifacts";

    pub(crate) fn new(task_dir: &'a Path) -> Self {
        Self { task_dir }
    }

    /// `worker/tasks/<taskId>/artifacts/` (`0700`): one staged copy per pending Artifact.
    pub(crate) fn artifacts_dir(self) -> PathBuf {
        self.task_dir.join(Self::ARTIFACTS)
    }

    /// One staged Artifact copy; the ID must already be validated as a safe path segment.
    pub(crate) fn artifact_path(self, artifact_id: &str) -> PathBuf {
        self.artifacts_dir().join(format!(".staging-{artifact_id}"))
    }

    pub(crate) fn progress_path(self) -> PathBuf {
        self.task_dir.join(Self::PROGRESS)
    }

    pub(crate) fn result_path(self) -> PathBuf {
        self.task_dir.join(Self::RESULT)
    }

    pub(crate) fn events_path(self) -> PathBuf {
        self.task_dir.join(Self::EVENTS)
    }

    pub(crate) fn stderr_path(self) -> PathBuf {
        self.task_dir.join(Self::STDERR)
    }
}
