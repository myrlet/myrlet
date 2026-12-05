//! Claude Code `--output-format stream-json` events.
//!
//! `system/init` supplies the session and model; assistant text, thinking and tool-use blocks
//! each seed their own item. `tool_use`, `tool_result` and `tool_progress` pair by tool ID.
//! Native `Bash`, `Read` and file edits select their specialized kinds. Background task
//! starts and completions pair by task ID, and `system/code_change_published` is a standalone
//! notification. An error `result` emits an error; a successful one supplies the Summary.
//!
//! Only top-level and previously unseen nested events are projected; verbatim thinking text,
//! signatures, file contents and stream deltas stay in the raw archive.

use std::collections::HashMap;

use serde_json::{Map, Value};

use myrlet_protocol as p;

use super::file_stats::{self, replacement_counts};
use super::{
    background_task_event, bool_field, bounded, command_event, error_event, file_change_event,
    file_read_event, first_string, first_u64, i64_field, input_value, lifecycle_event,
    message_event, notification_event, reasoning_event, string_field, summary, text_content,
    tool_call_event, u64_field, value_field, ActivityEvent, ActivityStatus, Pending, Projected,
    RunFacts,
};

/// Top-level event types that are known but never produce an Activity item.
const IGNORED_TYPES: &[&str] = &["stream_event", "status", "hook_started", "hook_response"];
/// System subtypes that are known but never produce an Activity item.
const IGNORED_SYSTEM: &[&str] = &["hook_started", "hook_response", "status"];

/// One started tool, retained so a completion or progress heartbeat renders the same kind.
enum PendingTool {
    Command {
        command: String,
    },
    FileRead {
        path: Option<String>,
        start_line: Option<u64>,
        line_limit: Option<u64>,
    },
    FileChange {
        path: String,
        action: p::FileAction,
        edits: Vec<(String, String)>,
        content: Option<String>,
    },
    Generic {
        name: String,
        input: Option<Value>,
    },
}

#[derive(Default)]
pub(crate) struct ClaudeParser {
    tools: Pending<PendingTool>,
    unknown: HashMap<String, u64>,
}

impl ClaudeParser {
    pub(crate) fn push(&mut self, value: &Value, facts: &mut RunFacts, out: &mut Vec<Projected>) {
        let Some(obj) = value.as_object() else {
            return;
        };
        if let Some(session) = string_field(obj, "session_id") {
            facts.session_id = Some(session.to_owned());
        }
        let parent = nested_parent(obj);
        match string_field(obj, "type") {
            Some("system") => self.push_system(obj, facts, parent.as_deref(), out),
            Some("assistant") => self.push_assistant(obj, parent.as_deref(), out),
            Some("user") => self.push_user(obj, parent.as_deref(), out),
            Some("tool_progress") => self.push_progress(obj, out),
            Some("result") => self.push_result(obj, facts, out),
            Some(kind) if IGNORED_TYPES.contains(&kind) => {}
            Some(kind) => {
                let subtype = string_field(obj, "subtype");
                self.unknown_event(kind, subtype, parent.as_deref(), out);
            }
            None => {}
        }
    }

    fn push_system(
        &mut self,
        obj: &Map<String, Value>,
        facts: &mut RunFacts,
        parent: Option<&str>,
        out: &mut Vec<Projected>,
    ) {
        let Some(subtype) = string_field(obj, "subtype") else {
            return;
        };
        match subtype {
            "init" => {
                if let Some(model) = string_field(obj, "model") {
                    facts.model = Some(model.to_owned());
                }
                if let Some(session) = string_field(obj, "session_id") {
                    facts.session_id = Some(session.to_owned());
                }
                out.push(Projected::Item(with_parent(
                    lifecycle_event(p::LifecycleScope::Session, p::LifecyclePhase::Start),
                    parent,
                    "system",
                    Some("init"),
                    None,
                    None,
                )));
            }
            "task_started" => {
                let task_id = first_string(obj, &["task_id", "taskId"])
                    .unwrap_or_else(|| "unknown".to_owned());
                let mut event = background_task_event(
                    Some(format!("bg:{task_id}")),
                    p::BackgroundTaskData {
                        task_id: task_id.clone(),
                        status: ActivityStatus::Running,
                        description: first_string(obj, &["description"]),
                        reported_status: first_string(obj, &["status"]),
                        summary: None,
                        duration_ms: None,
                    },
                );
                tag(&mut event, "system", Some("task_started"), Some(task_id));
                attach_parent(&mut event, parent);
                out.push(Projected::Item(event));
            }
            "task_notification" => {
                let task_id = first_string(obj, &["task_id", "taskId"]);
                let key = task_id.as_ref().map(|id| format!("bg:{id}"));
                let mut event = background_task_event(
                    key,
                    p::BackgroundTaskData {
                        task_id: task_id.clone().unwrap_or_else(|| "unknown".to_owned()),
                        status: ActivityStatus::Completed,
                        description: first_string(obj, &["description"]),
                        reported_status: first_string(obj, &["status"]),
                        summary: first_string(obj, &["summary"]),
                        duration_ms: first_u64(obj, &["duration_ms", "durationMs"]),
                    },
                );
                tag(&mut event, "system", Some("task_notification"), task_id);
                attach_parent(&mut event, parent);
                out.push(Projected::Item(event));
            }
            "code_change_published" => {
                let provider = first_string(obj, &["provider"]);
                let identifier = first_string(obj, &["identifier", "change_id", "id"]);
                let action =
                    first_string(obj, &["action"]).unwrap_or_else(|| "published".to_owned());
                let url = first_string(obj, &["url"]);
                let text = match (&provider, &identifier) {
                    (Some(provider), Some(id)) => format!("{provider} {action} {id}"),
                    _ => format!("code change {action}"),
                };
                let mut event = notification_event(p::NotificationData {
                    text,
                    action: Some(action),
                    provider,
                    identifier,
                    url,
                });
                tag(&mut event, "system", Some("code_change_published"), None);
                attach_parent(&mut event, parent);
                out.push(Projected::Item(event));
            }
            "thinking_tokens" => {
                // Estimates are only attributable when the event names a block. Otherwise the
                // estimate stays run-scoped and the raw archive keeps it.
                if let Some(block) = first_string(obj, &["block_id", "thinking_id", "id"]) {
                    let tokens = first_u64(obj, &["estimated_tokens", "estimatedTokens"]);
                    if let Some(tokens) = tokens {
                        let mut event = reasoning_event(
                            Some(format!("think:{block}")),
                            p::ReasoningData {
                                status: ActivityStatus::Running,
                                display_summary: None,
                                duration_ms: None,
                                estimated_tokens: Some(tokens),
                            },
                        );
                        tag(&mut event, "system", Some("thinking_tokens"), Some(block));
                        attach_parent(&mut event, parent);
                        out.push(Projected::Item(event));
                    }
                }
            }
            other if IGNORED_SYSTEM.contains(&other) => {}
            other => self.unknown_event("system", Some(other), parent, out),
        }
    }

    fn push_assistant(
        &mut self,
        obj: &Map<String, Value>,
        parent: Option<&str>,
        out: &mut Vec<Projected>,
    ) {
        let uuid = string_field(obj, "uuid").map(str::to_owned);
        let Some(blocks) = content_blocks(obj) else {
            return;
        };
        for (index, block) in blocks.iter().enumerate() {
            let Some(block) = block.as_object() else {
                continue;
            };
            let block_type = string_field(block, "type").unwrap_or("unknown");
            let key = uuid.as_ref().map(|uuid| format!("blk:{uuid}:{index}"));
            match block_type {
                "text" => {
                    if let Some(text) = string_field(block, "text") {
                        if !text.is_empty() {
                            let mut event =
                                message_event(key, p::MessageRole::Assistant, text.to_owned());
                            tag(&mut event, "assistant", Some("text"), None);
                            attach_parent(&mut event, parent);
                            out.push(Projected::Item(event));
                        }
                    }
                }
                "thinking" => {
                    // The verbatim `thinking` payload stays in the archive; only block metadata
                    // and a provider-supplied display summary are projected.
                    let display =
                        first_string(block, &["displaySummary", "display_summary", "summary"]);
                    let duration = first_u64(block, &["durationMs", "duration_ms"]);
                    let estimated = first_u64(block, &["estimatedTokens", "estimated_tokens"]);
                    let mut event = reasoning_event(
                        key,
                        p::ReasoningData {
                            status: ActivityStatus::Completed,
                            display_summary: display.map(|text| bounded(text, 4096)),
                            duration_ms: duration,
                            estimated_tokens: estimated,
                        },
                    );
                    tag(&mut event, "assistant", Some("thinking"), None);
                    attach_parent(&mut event, parent);
                    out.push(Projected::Item(event));
                }
                "tool_use" => {
                    let (Some(id), Some(name)) =
                        (string_field(block, "id"), string_field(block, "name"))
                    else {
                        continue;
                    };
                    if let Some(event) = self.start_tool(id, name, block.get("input"), parent) {
                        out.push(Projected::Item(event));
                    }
                }
                other => {
                    self.unknown_event("assistant", Some(other), parent, out);
                }
            }
        }
    }

    fn start_tool(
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

    fn push_user(
        &mut self,
        obj: &Map<String, Value>,
        parent: Option<&str>,
        out: &mut Vec<Projected>,
    ) {
        let uuid = string_field(obj, "uuid").map(str::to_owned);
        let Some(blocks) = content_blocks(obj) else {
            return;
        };
        for (index, block) in blocks.iter().enumerate() {
            let Some(block) = block.as_object() else {
                continue;
            };
            match string_field(block, "type") {
                Some("tool_result") => {
                    self.finish_tool(block, out);
                }
                Some("text") => {
                    let Some(text) = string_field(block, "text") else {
                        continue;
                    };
                    if text.is_empty() {
                        continue;
                    }
                    let key = uuid.as_ref().map(|uuid| format!("ublk:{uuid}:{index}"));
                    let mut event = message_event(key, p::MessageRole::User, text.to_owned());
                    if let p::ActivityData::Message(data) = &mut event.data {
                        data.is_synthetic = source_bool(block, obj, "isSynthetic", "is_synthetic");
                    }
                    tag(&mut event, "user", Some("text"), None);
                    attach_parent(&mut event, parent);
                    out.push(Projected::Item(event));
                }
                Some(other) => {
                    self.unknown_event("user", Some(other), parent, out);
                }
                None => {}
            }
        }
    }

    fn finish_tool(&mut self, block: &Map<String, Value>, out: &mut Vec<Projected>) {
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

    fn push_progress(&mut self, obj: &Map<String, Value>, out: &mut Vec<Projected>) {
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

    fn push_result(
        &mut self,
        obj: &Map<String, Value>,
        facts: &mut RunFacts,
        out: &mut Vec<Projected>,
    ) {
        if let Some(session) = string_field(obj, "session_id") {
            facts.session_id = Some(session.to_owned());
        }
        let text = string_field(obj, "result").map(str::to_owned);
        let is_error = bool_field(obj, "is_error") == Some(true);
        let stop_reason = first_string(obj, &["stop_reason", "terminal_reason", "subtype"]);
        // The session boundary always closes; its reported stop reason is observational only.
        let mut boundary = with_parent(
            lifecycle_event(p::LifecycleScope::Session, p::LifecyclePhase::End),
            None,
            "result",
            stop_reason.as_deref(),
            None,
            None,
        );
        if let p::ActivityData::Lifecycle(data) = &mut boundary.data {
            data.stop_reason = stop_reason.clone();
            data.will_retry = bool_field(obj, "will_retry");
            data.aborted = bool_field(obj, "aborted");
        }
        out.push(Projected::Item(boundary));

        if is_error {
            let detail = text
                .filter(|text| !text.is_empty())
                .or_else(|| stop_reason.clone())
                .unwrap_or_else(|| "the Harness reported an error".to_owned());
            out.push(Projected::Item(error_event(detail)));
        } else if let Some(text) = text {
            if !text.is_empty() {
                out.push(summary(text));
            }
        }
        if let Some(usage) = obj.get("usage").and_then(Value::as_object) {
            facts.usage = p::Usage {
                input_tokens: u64_field(usage, "input_tokens"),
                output_tokens: u64_field(usage, "output_tokens"),
                cache_read_tokens: u64_field(usage, "cache_read_input_tokens"),
                cache_write_tokens: u64_field(usage, "cache_creation_input_tokens"),
                reasoning_tokens: None,
            };
        }
    }

    /// Group repeated occurrences of one unfamiliar native type/subtype into one `unknown`
    /// item whose `count` grows, at the first occurrence's `seq`.
    fn unknown_event(
        &mut self,
        source_type: &str,
        subtype: Option<&str>,
        parent: Option<&str>,
        out: &mut Vec<Projected>,
    ) {
        let scope = parent.unwrap_or("-");
        let key = format!("unknown:{scope}:{source_type}:{}", subtype.unwrap_or("-"));
        let count = self.unknown.entry(key.clone()).or_insert(0);
        *count += 1;
        let mut event = ActivityEvent::new(
            p::ActivityKind::Unknown,
            p::ActivityData::Unknown(p::UnknownData { count: *count }),
        );
        event.key = Some(key);
        event.source_type = Some(source_type.to_owned());
        event.source_subtype = subtype.map(str::to_owned);
        attach_parent(&mut event, parent);
        out.push(Projected::Item(event));
    }

    /// Claude declares its Summary in the `result` event, so it has nothing to flush.
    pub(crate) fn finish(&mut self, _out: &mut Vec<Projected>) {}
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

fn content_blocks(obj: &Map<String, Value>) -> Option<&Vec<Value>> {
    obj.get("message")?.as_object()?.get("content")?.as_array()
}

/// The parent tool ID of a nested/subagent event, when the source reports one.
fn nested_parent(obj: &Map<String, Value>) -> Option<String> {
    obj.get("parent_tool_use_id")
        .and_then(Value::as_str)
        .map(|id| format!("tool:{id}"))
}

fn source_bool(
    block: &Map<String, Value>,
    event: &Map<String, Value>,
    a: &str,
    b: &str,
) -> Option<bool> {
    bool_field(block, a)
        .or_else(|| bool_field(block, b))
        .or_else(|| bool_field(event, a))
        .or_else(|| bool_field(event, b))
}

fn tag(
    event: &mut ActivityEvent,
    source_type: &str,
    subtype: Option<&str>,
    source_id: Option<String>,
) {
    event.source_type = Some(source_type.to_owned());
    event.source_subtype = subtype.map(str::to_owned);
    event.source_id = source_id;
}

fn attach_parent(event: &mut ActivityEvent, parent: Option<&str>) {
    event.parent_key = parent.map(str::to_owned);
}

#[allow(clippy::too_many_arguments)]
fn with_parent(
    mut event: ActivityEvent,
    parent: Option<&str>,
    source_type: &str,
    subtype: Option<&str>,
    source_id: Option<String>,
    timestamp: Option<i64>,
) -> ActivityEvent {
    event.parent_key = parent.map(str::to_owned);
    event.source_type = Some(source_type.to_owned());
    event.source_subtype = subtype.map(str::to_owned);
    event.source_id = source_id;
    event.timestamp_ms = timestamp;
    event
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

// Keep the `i64_field` import meaningful for timestamp extraction if a source adds one.
#[allow(dead_code)]
fn timestamp_of(obj: &Map<String, Value>) -> Option<i64> {
    i64_field(obj, "timestamp_ms").or_else(|| i64_field(obj, "timestampMs"))
}
