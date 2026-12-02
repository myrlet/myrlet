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

    pub(crate) fn new(task_dir: &'a Path) -> Self {
        Self { task_dir }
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
