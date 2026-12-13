//! The file names inside one Task directory, defined exactly once.

use std::path::{Path, PathBuf};

/// Paths inside one private `worker/tasks/<taskId>/` directory.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TaskPaths<'a> {
    task_dir: &'a Path,
}

impl<'a> TaskPaths<'a> {
    /// Per-Round directory: `rounds/<number>/`.
    const ROUNDS: &'static str = "rounds";
    /// Harness-authored Progress file inside one Round directory; the Worker never writes it.
    const PROGRESS: &'static str = "progress.json";
    /// Harness-authored Markdown Task Result file; the Worker never writes it.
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

    /// `worker/tasks/<taskId>/rounds/` (`0700`): one directory per Round.
    pub(crate) fn rounds_dir(self) -> PathBuf {
        self.task_dir.join(Self::ROUNDS)
    }

    /// One Round directory. The number is validated by the caller as a positive Round number.
    pub(crate) fn round_dir(self, number: u32) -> PathBuf {
        self.rounds_dir().join(number.to_string())
    }

    /// `<rounds>/<number>/progress.json`: the latest Progress snapshot of that Round.
    pub(crate) fn round_progress_path(self, number: u32) -> PathBuf {
        self.round_dir(number).join(Self::PROGRESS)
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
