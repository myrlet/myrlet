//! The Task definition and submit requests shared by the adapter and process-group topics.

use std::path::Path;

use myrlet_protocol::{ExecutorKind, TaskDefinition, TaskId};
use myrlet_worker::SubmitRequest;

pub(super) fn submit_request(task_dir: &Path) -> SubmitRequest {
    submit_request_with(task_dir, "task_01")
}

pub(super) fn submit_request_with(task_dir: &Path, task_id: &str) -> SubmitRequest {
    let task: TaskDefinition =
        serde_json::from_str(r#"{"title":"Build","prompt":"Run the test suite."}"#).unwrap();
    SubmitRequest {
        task_id: TaskId::new(task_id),
        task,
        task_dir: task_dir.to_path_buf(),
        executor_kind: ExecutorKind::Process,
        startup_prompt: String::new(),
        hub_url: None,
        hub_ca_file: None,
        native_session: Default::default(),
        previous_task: None,
    }
}
