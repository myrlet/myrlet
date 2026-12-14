//! System-owned runtime facts for one Worker execution, rendered into the Task section of the
//! Context (`context.md#context`).
//!
//! The Worker owns the per-Task layout: one versioned `task.json` checkpoint, one Task-wide
//! `result.md`, and per-Round files under `rounds/<number>/`. This module owns only the path
//! names handed to the Harness; it never reads or writes the files.

/// The Round-local file name a Harness rewrites to publish one complete Progress snapshot.
const PROGRESS_FILE_NAME: &str = "progress.json";
/// The Task-wide Markdown Result file name.
const RESULT_FILE_NAME: &str = "result.md";

/// Worker-owned paths and the current Round for one claimed Task execution.
///
/// The Worker supplies a Progress path only while the identified Round is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRuntimeFacts {
    pub task_directory: String,
    pub rounds_directory: String,
    /// The Round whose `progress.json` the Harness should write; `null` before a Round opens.
    pub round_number: Option<u32>,
    /// The open Round's Progress file, or `null` while no Round is open.
    pub progress_file: Option<String>,
    /// The Task-wide Result file, maintained across Rounds.
    pub result_file: String,
}

impl TaskRuntimeFacts {
    /// Build the facts for a Task directory and its current Round, if any.
    pub fn new(task_directory: String, round_number: Option<u32>) -> Self {
        let rounds_directory = format!("{task_directory}/rounds");
        let progress_file =
            round_number.map(|number| format!("{rounds_directory}/{number}/{PROGRESS_FILE_NAME}"));
        let result_file = format!("{task_directory}/{RESULT_FILE_NAME}");
        Self {
            task_directory,
            rounds_directory,
            round_number,
            progress_file,
            result_file,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_facts_name_the_versioned_round_layout() {
        let open = TaskRuntimeFacts::new("/home/w/tasks/T".into(), Some(2));
        assert_eq!(open.rounds_directory, "/home/w/tasks/T/rounds");
        assert_eq!(open.round_number, Some(2));
        assert_eq!(
            open.progress_file.as_deref(),
            Some("/home/w/tasks/T/rounds/2/progress.json")
        );
        assert_eq!(open.result_file, "/home/w/tasks/T/result.md");

        let idle = TaskRuntimeFacts::new("/home/w/tasks/T".into(), None);
        assert_eq!(idle.round_number, None);
        assert_eq!(idle.progress_file, None);
        assert_eq!(idle.result_file, "/home/w/tasks/T/result.md");
    }

    #[test]
    fn render_names_each_path_and_the_open_round() {
        let facts = TaskRuntimeFacts::new("/home/w/tasks/T".into(), Some(3));
        let rendered = super::super::render::task_runtime_facts(&facts);
        assert!(rendered.contains("Task directory: /home/w/tasks/T\n"));
        assert!(rendered.contains("Rounds directory: /home/w/tasks/T/rounds\n"));
        assert!(rendered.contains("Current Round: 3\n"));
        assert!(rendered.contains("Progress file: /home/w/tasks/T/rounds/3/progress.json\n"));
        assert!(rendered.contains("Result file: /home/w/tasks/T/result.md\n"));

        let rendered = super::super::render::task_runtime_facts(&TaskRuntimeFacts::new(
            "/home/w/tasks/T".into(),
            None,
        ));
        assert!(rendered.contains("Current Round: none\n"));
        assert!(!rendered.contains("Progress file:"));
    }
}
