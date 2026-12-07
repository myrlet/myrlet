use serde_json::{Map, Value};

use myrlet_protocol as p;

use super::super::file_stats::{self, replacement_counts};
use super::super::{
    bool_field, bounded, command_event, file_change_event, file_read_event, first_string,
    first_u64, input_value, string_field, text_content, tool_call_event, u64_field, value_field,
    ActivityEvent, ActivityStatus, Projected,
};
use super::{attach_parent, tag, ClaudeParser, PendingTool};

impl ClaudeParser {
    pub(super) fn start_tool(
        &mut self,
        id: &str,
        name: &str,
        input: Option<&Value>,
        parent: Option<&str>,
    ) -> Option<ActivityEvent> {
        let key = Some(format!("tool:{id}"));
        let source = Some(id.to_owned());
        match name {
            "Bash" => {
                let command = input
                    .and_then(|input| value_field(input, "command"))
                    .unwrap_or_default()
                    .to_owned();
                self.tools.insert(
                    id.to_owned(),
                    PendingTool::Command {
                        command: command.clone(),
                    },
                );
                let mut event = command_event(
                    key,
                    command,
                    ActivityStatus::Running,
                    None,
                    None,
                    None,
                    None,
                );
                tag(&mut event, "tool_use", Some(name), source);
                attach_parent(&mut event, parent);
                Some(event)
            }
            "Read" => {
                let data = p::FileReadData {
                    status: ActivityStatus::Running,
                    duration_ms: None,
                    is_error: None,
                    progress: None,
                    path: input
                        .and_then(|input| value_field(input, "file_path"))
                        .map(str::to_owned),
                    start_line: input.and_then(|input| u64_field(input.as_object()?, "offset")),
                    line_limit: input.and_then(|input| u64_field(input.as_object()?, "limit")),
                };
                self.tools.insert(
                    id.to_owned(),
                    PendingTool::FileRead {
                        path: data.path.clone(),
                        start_line: data.start_line,
                        line_limit: data.line_limit,
                    },
                );
                let mut event = file_read_event(key, data);
                tag(&mut event, "tool_use", Some(name), source);
                attach_parent(&mut event, parent);
                Some(event)
            }
            "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => {
                let path = input
                    .and_then(|input| {
                        first_string(input.as_object()?, &["file_path", "notebook_path", "path"])
                    })
                    .unwrap_or_else(|| "unknown".to_owned());
                let (action, edits, content) = classify_file_tool(name, input);
                let file = file_stats::file_change(path.clone(), action, None, None);
                self.tools.insert(
                    id.to_owned(),
                    PendingTool::FileChange {
                        path: path.clone(),
                        action,
                        edits,
                        content,
                    },
                );
                let mut event = file_change_event(
                    key,
                    p::FileChangeData {
                        status: ActivityStatus::Running,
                        duration_ms: None,
                        is_error: None,
                        progress: None,
                        files: vec![file],
                    },
                );
                tag(&mut event, "tool_use", Some(name), source);
                attach_parent(&mut event, parent);
                Some(event)
            }
            _ => {
                let input_value = input_value(input);
                self.tools.insert(
                    id.to_owned(),
                    PendingTool::Generic {
                        name: name.to_owned(),
                        input: input_value.clone(),
                    },
                );
                let mut event = tool_call_event(
                    key,
                    p::ToolCallData {
                        status: ActivityStatus::Running,
                        duration_ms: None,
                        is_error: None,
                        progress: None,
                        name: name.to_owned(),
                        input: input_value,
                        output: None,
                    },
                );
                tag(&mut event, "tool_use", Some(name), source);
                attach_parent(&mut event, parent);
                Some(event)
            }
        }
    }

    pub(super) fn finish_tool(&mut self, block: &Map<String, Value>, out: &mut Vec<Projected>) {
        let Some(id) = string_field(block, "tool_use_id") else {
            return;
        };
        let output = block.get("content").and_then(text_content);
        let is_error = block.get("is_error").and_then(Value::as_bool);
        let key = Some(format!("tool:{id}"));
        let Some(pending) = self.tools.remove(id) else {
            // A completion without a start is still visible, as a generic tool observation.
            let name =
                first_string(block, &["tool_name", "name"]).unwrap_or_else(|| "unknown".to_owned());
            let mut event = tool_call_event(
                key,
                p::ToolCallData {
                    status: ActivityStatus::Completed,
                    duration_ms: None,
                    is_error,
                    progress: None,
                    name,
                    input: None,
                    output,
                },
            );
            tag(&mut event, "user", Some("tool_result"), Some(id.to_owned()));
            out.push(Projected::Item(event));
            return;
        };
        let event = match pending {
            PendingTool::Command { command } => {
                let mut event = command_event(
                    key,
                    command,
                    ActivityStatus::Completed,
                    output,
                    is_error,
                    None,
                    None,
                );
                tag(&mut event, "user", Some("tool_result"), Some(id.to_owned()));
                event
            }
            PendingTool::FileRead {
                path,
                start_line,
                line_limit,
            } => {
                let mut event = file_read_event(
                    key,
                    p::FileReadData {
                        status: ActivityStatus::Completed,
                        duration_ms: None,
                        is_error,
                        progress: None,
                        path,
                        start_line,
                        line_limit,
                    },
                );
                tag(&mut event, "user", Some("tool_result"), Some(id.to_owned()));
                event
            }
            PendingTool::FileChange {
                path,
                action,
                edits,
                content,
            } => {
                let counts = if is_error == Some(true) {
                    None
                } else {
                    file_counts(action, &edits, content.as_deref())
                };
                let mut event = file_change_event(
                    key,
                    p::FileChangeData {
                        status: ActivityStatus::Completed,
                        duration_ms: None,
                        is_error,
                        progress: None,
                        files: vec![file_stats::file_change(path, action, None, counts)],
                    },
                );
                tag(&mut event, "user", Some("tool_result"), Some(id.to_owned()));
                event
            }
            PendingTool::Generic { name, input } => {
                let mut event = tool_call_event(
                    key,
                    p::ToolCallData {
                        status: ActivityStatus::Completed,
                        duration_ms: None,
                        is_error,
                        progress: None,
                        name,
                        input,
                        output,
                    },
                );
                tag(&mut event, "user", Some("tool_result"), Some(id.to_owned()));
                event
            }
        };
        out.push(Projected::Item(event));
    }

    pub(super) fn push_progress(&mut self, obj: &Map<String, Value>, out: &mut Vec<Projected>) {
        let Some(id) = string_field(obj, "tool_use_id") else {
            return;
        };
        let Some(pending) = self.tools.get(id) else {
            return;
        };
        let elapsed = first_u64(obj, &["elapsed_time_seconds", "elapsedSeconds"]);
        let progress = match elapsed {
            Some(seconds) => format!("elapsed {seconds}s"),
            None => "progress reported".to_owned(),
        };
        let key = Some(format!("tool:{id}"));
        let mut event = match pending {
            PendingTool::Command { command } => command_event(
                key,
                command.clone(),
                ActivityStatus::Running,
                None,
                None,
                None,
                None,
            ),
            PendingTool::FileRead {
                path,
                start_line,
                line_limit,
            } => file_read_event(
                key,
                p::FileReadData {
                    status: ActivityStatus::Running,
                    duration_ms: None,
                    is_error: None,
                    progress: None,
                    path: path.clone(),
                    start_line: *start_line,
                    line_limit: *line_limit,
                },
            ),
            PendingTool::FileChange { path, action, .. } => file_change_event(
                key,
                p::FileChangeData {
                    status: ActivityStatus::Running,
                    duration_ms: None,
                    is_error: None,
                    progress: None,
                    files: vec![file_stats::file_change(path.clone(), *action, None, None)],
                },
            ),
            PendingTool::Generic { name, input } => tool_call_event(
                key,
                p::ToolCallData {
                    status: ActivityStatus::Running,
                    duration_ms: None,
                    is_error: None,
                    progress: None,
                    name: name.clone(),
                    input: input.clone(),
                    output: None,
                },
            ),
        };
        set_progress(&mut event, progress);
        let name = string_field(obj, "tool_name").map(str::to_owned);
        tag(
            &mut event,
            "tool_progress",
            name.as_deref(),
            Some(id.to_owned()),
        );
        out.push(Projected::Item(event));
    }
}

/// File-tool classification and the evidence needed to count lines on success.
fn classify_file_tool(
    name: &str,
    input: Option<&Value>,
) -> (p::FileAction, Vec<(String, String)>, Option<String>) {
    let obj = input.and_then(Value::as_object);
    match name {
        "Write" => (
            p::FileAction::Create,
            Vec::new(),
            obj.and_then(|obj| string_field(obj, "content"))
                .map(str::to_owned),
        ),
        "MultiEdit" => {
            let edits = obj
                .and_then(|obj| obj.get("edits"))
                .and_then(Value::as_array)
                .map(|edits| {
                    edits
                        .iter()
                        .filter_map(|edit| {
                            let edit = edit.as_object()?;
                            Some((
                                string_field(edit, "old_string")?.to_owned(),
                                string_field(edit, "new_string")?.to_owned(),
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default();
            (p::FileAction::Modify, edits, None)
        }
        "Edit" => {
            // `replace_all` applies an unknown number of times, so per-operation counts would
            // be invented; keep them unknown rather than reporting one replacement.
            if obj.and_then(|obj| bool_field(obj, "replace_all")) == Some(true) {
                return (p::FileAction::Modify, Vec::new(), None);
            }
            let pair = obj.and_then(|obj| {
                Some((
                    string_field(obj, "old_string")?.to_owned(),
                    string_field(obj, "new_string")?.to_owned(),
                ))
            });
            (p::FileAction::Modify, pair.into_iter().collect(), None)
        }
        // Notebook cell edits do not expose a complete before/after text.
        _ => (p::FileAction::Modify, Vec::new(), None),
    }
}

/// Evidence-based counts for a successful file change, or `None` when evidence is partial.
fn file_counts(
    action: p::FileAction,
    edits: &[(String, String)],
    content: Option<&str>,
) -> Option<(u64, u64)> {
    if let Some(content) = content {
        return match action {
            p::FileAction::Create => file_stats::creation_counts(content),
            p::FileAction::Delete => file_stats::deletion_counts(content),
            _ => None,
        };
    }
    if edits.is_empty() {
        return None;
    }
    let mut added = 0;
    let mut deleted = 0;
    for (old, new) in edits {
        let (more_added, more_deleted) = replacement_counts(old, new);
        added += more_added;
        deleted += more_deleted;
    }
    Some((added, deleted))
}

fn set_progress(event: &mut ActivityEvent, progress: String) {
    use p::ActivityData;
    let progress = bounded(progress, 512);
    match &mut event.data {
        ActivityData::Command(data) => data.progress = Some(progress),
        ActivityData::FileRead(data) => data.progress = Some(progress),
        ActivityData::FileChange(data) => data.progress = Some(progress),
        ActivityData::ToolCall(data) => data.progress = Some(progress),
        _ => {}
    }
}
