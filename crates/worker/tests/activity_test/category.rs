//! Deterministic `toolCall` category mapping across Pi, Claude, Codex, and ACP.

use protocol as p;
use serde_json::{json, Value};

use super::support::{parse, stream};

type ToolSummary = (Option<String>, String, Option<p::ToolCallCategory>);

fn tool_calls(events: &[execution::ActivityEvent]) -> Vec<ToolSummary> {
    events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::ToolCall(data) => {
                Some((event.source_id.clone(), data.name.clone(), data.category))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn pi_tool_names_map_to_categories() {
    let cases = [
        ("bash", p::ToolCallCategory::Shell),
        ("read", p::ToolCallCategory::Read),
        ("grep", p::ToolCallCategory::Read),
        ("find", p::ToolCallCategory::Read),
        ("ls", p::ToolCallCategory::Read),
        ("edit", p::ToolCallCategory::Edit),
        ("write", p::ToolCallCategory::Write),
        ("mcp__srv__query", p::ToolCallCategory::Mcp),
        ("custom_tool", p::ToolCallCategory::Other),
    ];
    let records: Vec<Value> = cases
        .iter()
        .enumerate()
        .map(|(index, (name, _))| {
            json!({
                "type": "tool_execution_end",
                "toolCallId": format!("pi-{index}"),
                "toolName": name,
                "result": {"content": [{"type": "text", "text": "ok"}]},
                "isError": false,
            })
        })
        .collect();
    let (events, _) = parse(execution::HarnessKind::Pi, &stream(&records));
    let calls = tool_calls(&events);
    assert_eq!(calls.len(), cases.len());
    for (index, ((name, expected), (source_id, actual_name, category))) in
        cases.iter().zip(calls).enumerate()
    {
        assert_eq!(source_id, Some(format!("pi-{index}")));
        assert_eq!(actual_name, *name);
        assert_eq!(category, Some(*expected), "{name}");
    }
}

#[test]
fn claude_tool_names_map_to_categories() {
    let cases = [
        ("Bash", p::ToolCallCategory::Shell),
        ("Read", p::ToolCallCategory::Read),
        ("Glob", p::ToolCallCategory::Read),
        ("Grep", p::ToolCallCategory::Read),
        ("LS", p::ToolCallCategory::Read),
        ("Edit", p::ToolCallCategory::Edit),
        ("MultiEdit", p::ToolCallCategory::Edit),
        ("NotebookEdit", p::ToolCallCategory::Edit),
        ("Write", p::ToolCallCategory::Write),
        ("mcp__srv__query", p::ToolCallCategory::Mcp),
        ("WebSearch", p::ToolCallCategory::Other),
    ];
    let records: Vec<Value> = cases
        .iter()
        .enumerate()
        .map(|(index, (name, _))| {
            json!({
                "type": "assistant",
                "message": {
                    "role": "assistant",
                    "content": [{
                        "type": "tool_use",
                        "id": format!("claude-{index}"),
                        "name": name,
                        "input": {}
                    }]
                },
                "parent_tool_use_id": null
            })
        })
        .collect();
    let (events, _) = parse(execution::HarnessKind::Claude, &stream(&records));
    let calls = tool_calls(&events);
    assert_eq!(calls.len(), cases.len());
    for ((name, expected), (_, actual_name, category)) in cases.iter().zip(calls) {
        assert_eq!(actual_name, *name);
        assert_eq!(category, Some(*expected), "{name}");
    }

    let orphan = json!({
        "type": "user",
        "message": {
            "role": "user",
            "content": [{
                "type": "tool_result",
                "tool_use_id": "orphan-1",
                "tool_name": "Write",
                "content": "done",
                "is_error": false
            }]
        },
        "parent_tool_use_id": null
    });
    let (events, _) = parse(execution::HarnessKind::Claude, &orphan.to_string());
    let calls = tool_calls(&events);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1, "Write");
    assert_eq!(calls[0].2, Some(p::ToolCallCategory::Write));
}

#[test]
fn codex_item_types_map_to_categories() {
    let records = [
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"cmd","type":"commandExecution","command":"true",
                "status":"completed","exitCode":0,"aggregatedOutput":"ok\n"}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"file","type":"fileChange","status":"completed",
                "changes":[{"path":"/work/a.txt",
                    "kind":{"type":"update","move_path":null},"diff":"@@ -1 +1 @@"}]}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"mcp","type":"mcpToolCall","server":"srv","tool":"read",
                "status":"completed","arguments":{},"result":{"content":[]},"error":null}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"web","type":"webSearch","query":"rust","status":"completed"}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"collab","type":"collabAgentToolCall","tool":"spawnAgent",
                "status":"completed","senderThreadId":"th","receiverThreadIds":["child"],
                "agentsStates":{}}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"dynamic","type":"dynamicToolCall","namespace":"ns","tool":"lookup",
                "status":"completed","success":true,"arguments":{}}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"fn","type":"functionCallOutput","name":"my_fn",
                "output":[{"type":"input_text","text":"result"}]}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"image","type":"imageGeneration","status":"completed"}}}),
    ];
    let (events, _) = parse(execution::HarnessKind::Codex, &stream(&records));
    let calls: std::collections::HashMap<_, _> = tool_calls(&events)
        .into_iter()
        .map(|(source_id, name, category)| (source_id.unwrap(), (name, category)))
        .collect();
    assert_eq!(
        calls["cmd"],
        (
            "commandExecution".to_owned(),
            Some(p::ToolCallCategory::Shell)
        )
    );
    assert_eq!(
        calls["file"],
        ("fileChange".to_owned(), Some(p::ToolCallCategory::Edit))
    );
    assert_eq!(
        calls["mcp"],
        ("srv/read".to_owned(), Some(p::ToolCallCategory::Mcp))
    );
    assert_eq!(
        calls["web"],
        (
            "web_search: rust".to_owned(),
            Some(p::ToolCallCategory::Other)
        )
    );
    assert_eq!(
        calls["collab"],
        ("spawnAgent".to_owned(), Some(p::ToolCallCategory::Other))
    );
    assert_eq!(
        calls["dynamic"],
        ("ns/lookup".to_owned(), Some(p::ToolCallCategory::Other))
    );
    assert_eq!(
        calls["fn"],
        ("my_fn".to_owned(), Some(p::ToolCallCategory::Other))
    );
    assert_eq!(
        calls["image"],
        (
            "imageGeneration".to_owned(),
            Some(p::ToolCallCategory::Other)
        )
    );
}

#[test]
fn acp_tool_kinds_and_name_fallback_map_to_categories() {
    let cases = [
        (
            "t-exec",
            "Bash",
            Some("execute"),
            p::ToolCallCategory::Shell,
        ),
        ("t-read", "Read", Some("read"), p::ToolCallCategory::Read),
        (
            "t-search",
            "Grep",
            Some("search"),
            p::ToolCallCategory::Read,
        ),
        ("t-edit", "Edit", Some("edit"), p::ToolCallCategory::Edit),
        (
            "t-delete",
            "Delete",
            Some("delete"),
            p::ToolCallCategory::Edit,
        ),
        ("t-move", "Move", Some("move"), p::ToolCallCategory::Edit),
        (
            "t-fetch",
            "Fetch",
            Some("fetch"),
            p::ToolCallCategory::Other,
        ),
        (
            "t-think",
            "Think",
            Some("think"),
            p::ToolCallCategory::Other,
        ),
        (
            "t-kind-other-name",
            "Write",
            Some("other"),
            p::ToolCallCategory::Write,
        ),
        (
            "t-kind-other-mcp",
            "mcp__srv__query",
            Some("other"),
            p::ToolCallCategory::Mcp,
        ),
        (
            "t-missing-kind",
            "mystery",
            None,
            p::ToolCallCategory::Other,
        ),
    ];
    let mut records = vec![
        json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}),
        json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1"}}),
    ];
    for (id, title, kind, _) in cases {
        let mut update = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": id,
            "title": title,
            "status": "in_progress",
        });
        if let Some(kind) = kind {
            update["kind"] = json!(kind);
        }
        records.push(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": "s1", "update": update}
        }));
    }
    records.push(json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {"sessionId": "s1", "update": {
            "sessionUpdate": "tool_call_update",
            "toolCallId": "t-exec",
            "status": "completed",
        }}
    }));
    let (events, _) = parse(execution::HarnessKind::Acp, &stream(&records));
    let calls: std::collections::HashMap<_, _> = tool_calls(&events)
        .into_iter()
        .map(|(source_id, name, category)| (source_id.unwrap(), (name, category)))
        .collect();
    for (id, title, _, expected) in cases {
        assert_eq!(
            calls[id],
            (title.to_owned(), Some(expected)),
            "{id} ({title})"
        );
    }
}
