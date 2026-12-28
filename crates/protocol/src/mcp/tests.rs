use super::*;
use serde_json::Value;

#[test]
fn catalog_and_tool_enum_stay_in_sync() {
    let catalog: Vec<_> = mcp_tools()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    let enum_names: Vec<_> = McpTool::all().map(McpTool::name).collect();
    assert_eq!(catalog, enum_names);
    for tool in McpTool::all() {
        assert_eq!(McpTool::parse(tool.name()), Some(tool));
    }
}

#[test]
fn chat_post_describes_passive_and_active_delivery() {
    let post = mcp_tools()
        .iter()
        .find(|tool| tool["name"] == McpTool::ChatPost.name())
        .unwrap();
    let description = post["description"].as_str().unwrap();
    assert!(description.contains("omit mentions"));
    assert!(description.contains("start a new Round on an idle Task"));
}

#[test]
fn every_tool_has_all_standard_annotations() {
    for tool in mcp_tools() {
        let name = tool["name"].as_str().unwrap();
        let annotations = tool["annotations"].as_object().unwrap();
        for key in [
            "readOnlyHint",
            "destructiveHint",
            "idempotentHint",
            "openWorldHint",
        ] {
            assert!(
                annotations.get(key).is_some_and(Value::is_boolean),
                "{name} is missing boolean {key}"
            );
        }
    }
}

#[test]
fn mode_classification_covers_every_tool_once() {
    for tool in mcp_tools() {
        let name = tool["name"].as_str().unwrap();
        assert!(mcp_tool_mode(name).is_some(), "{name} has no mode");
    }
    assert_eq!(
        mcp_tools_for_caller(McpMode::ReadOnly, false)
            .iter()
            .filter(|tool| tool["annotations"]["readOnlyHint"] != Value::Bool(true))
            .count(),
        0,
        "read_only must expose only readOnlyHint tools"
    );
    assert!(!McpMode::ReadOnly.allows("myrlet_append_task"));
    assert!(McpMode::LightActions.allows("myrlet_append_task"));
    assert!(!McpMode::LightActions.allows("myrlet_submit_task"));
    assert!(McpMode::Full.allows("myrlet_submit_task"));
    assert_eq!(McpMode::parse("read_only"), Some(McpMode::ReadOnly));
    assert_eq!(McpMode::parse("light_actions"), Some(McpMode::LightActions));
    assert_eq!(McpMode::parse("full"), Some(McpMode::Full));
    assert_eq!(McpMode::parse("admin"), None);
}

#[test]
fn report_progress_requires_progress_in_the_shared_schema() {
    let tool = mcp_tools()
        .iter()
        .find(|tool| tool["name"] == "myrlet_report_progress")
        .expect("report_progress tool");
    assert_eq!(
        tool["inputSchema"]["required"],
        serde_json::json!(["task_id", "progress"])
    );
}

#[test]
fn read_only_mode_matches_the_documented_admin_catalog() {
    let names: Vec<_> = mcp_tools_for_caller(McpMode::ReadOnly, false)
        .into_iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "myrlet_list_tasks",
            "myrlet_show_task",
            "myrlet_chat_list",
            "myrlet_list_messages",
            "myrlet_show_doc",
            "myrlet_watch_attention",
            "myrlet_stats",
            "myrlet_list_workers",
            "myrlet_list_roles",
            "myrlet_owner_brief",
        ]
    );
}

#[test]
fn caller_visibility_splits_worker_and_admin_catalogs() {
    let admin: Vec<_> = mcp_tools_for_caller(McpMode::Full, false)
        .into_iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    let worker: Vec<_> = mcp_tools_for_caller(McpMode::Full, true)
        .into_iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert!(admin.contains(&"myrlet_list_tasks"));
    assert!(!admin.contains(&"myrlet_claim_task"));
    assert_eq!(
        worker,
        vec![
            "myrlet_claim_task",
            "myrlet_report_progress",
            "myrlet_report_result",
            "myrlet_register_link",
            "myrlet_settle_task",
        ]
    );
    assert!(mcp_tools_for_caller(McpMode::ReadOnly, true).is_empty());
    assert!(!mcp_tools_for_caller(McpMode::LightActions, true)
        .iter()
        .any(|tool| tool["name"] == "myrlet_claim_task"));
}

#[test]
fn report_progress_requires_inline_progress() {
    let tool = mcp_tools()
        .iter()
        .find(|tool| tool["name"] == "myrlet_report_progress")
        .expect("report_progress tool");
    let required: Vec<_> = tool["inputSchema"]["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert_eq!(required, vec!["task_id", "progress"]);
    assert!(tool["description"]
        .as_str()
        .unwrap()
        .contains("inline progress step array is required"));
}
