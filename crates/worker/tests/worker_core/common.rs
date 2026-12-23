//! The Task definition and submit requests shared by the adapter and process-group topics.

use std::path::Path;

use execution::SubmitRequest;
use protocol::{TaskDefinition, TaskId};

pub(super) fn submit_request(task_dir: &Path) -> SubmitRequest {
    submit_request_with(task_dir, "R1DX502S605EFK24")
}

pub(super) fn submit_request_with(task_dir: &Path, task_id: &str) -> SubmitRequest {
    let task: TaskDefinition =
        serde_json::from_str(r#"{"title":"Build","prompt":"Run the test suite."}"#).unwrap();
    let (lifecycle, _receiver) = tokio::sync::mpsc::unbounded_channel();
    SubmitRequest {
        task_id: TaskId::new(task_id).unwrap(),
        task,
        task_dir: task_dir.to_path_buf(),
        startup_prompt: String::new(),
        hub_url: None,
        hub_ca_file: None,
        lifecycle,
        activity_boundaries: None,
        on_spawn: None,
    }
}
