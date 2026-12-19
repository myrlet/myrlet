//! Normalized `toolCall` category mapping shared by the Worker Harness adapters.
//!
//! `ToolCallData::name` stays the Harness-native display name. This module only classifies
//! common native tool names and ACP tool kinds into the wire `category` enum so clients do
//! not hardcode per-Harness vocabularies. Classification is observational and never changes
//! the tool input/output projection or its bounds.

use protocol::ToolCallCategory;

/// Classify a native tool name. Unknown names are `other`.
pub(crate) fn from_name(name: &str) -> ToolCallCategory {
    let lower = name.trim().to_ascii_lowercase();
    if is_mcp_name(&lower) {
        return ToolCallCategory::Mcp;
    }
    match lower.as_str() {
        "bash" | "sh" | "shell" | "zsh" | "exec" | "execute" | "command" | "commandexecution"
        | "run_command" | "bashoutput" | "killshell" => ToolCallCategory::Shell,
        "read" | "readfile" | "read_file" | "view" | "cat" | "ls" | "list" | "glob" | "grep"
        | "find" | "search" | "notebookread" => ToolCallCategory::Read,
        "edit" | "multiedit" | "multi_edit" | "filechange" | "file_change" | "notebookedit"
        | "applypatch" | "apply_patch" | "patch" => ToolCallCategory::Edit,
        "write" | "writefile" | "write_file" | "create" | "createfile" | "create_file" => {
            ToolCallCategory::Write
        }
        _ => ToolCallCategory::Other,
    }
}

/// Classify an ACP `tool_call.kind`. Returns `None` when the native kind is absent,
/// generic (`other`), or unrecognized so the caller can fall back to the display name.
pub(crate) fn from_acp_kind(kind: &str) -> Option<ToolCallCategory> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "execute" => Some(ToolCallCategory::Shell),
        "read" | "search" => Some(ToolCallCategory::Read),
        "edit" | "delete" | "move" => Some(ToolCallCategory::Edit),
        "think" | "fetch" => Some(ToolCallCategory::Other),
        _ => None,
    }
}

fn is_mcp_name(lower: &str) -> bool {
    lower == "mcp"
        || lower.starts_with("mcp_")
        || lower.starts_with("mcptool")
        || lower.starts_with("list_mcp_resource")
        || lower.starts_with("read_mcp_resource")
        || lower.starts_with("listmcpresource")
        || lower.starts_with("readmcpresource")
        || lower == "refreshmcptools"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_pi_and_claude_tool_names_map_deterministically() {
        for (name, expected) in [
            ("bash", ToolCallCategory::Shell),
            ("Bash", ToolCallCategory::Shell),
            ("commandExecution", ToolCallCategory::Shell),
            ("read", ToolCallCategory::Read),
            ("Read", ToolCallCategory::Read),
            ("grep", ToolCallCategory::Read),
            ("Grep", ToolCallCategory::Read),
            ("find", ToolCallCategory::Read),
            ("Glob", ToolCallCategory::Read),
            ("ls", ToolCallCategory::Read),
            ("LS", ToolCallCategory::Read),
            ("edit", ToolCallCategory::Edit),
            ("Edit", ToolCallCategory::Edit),
            ("MultiEdit", ToolCallCategory::Edit),
            ("NotebookEdit", ToolCallCategory::Edit),
            ("fileChange", ToolCallCategory::Edit),
            ("write", ToolCallCategory::Write),
            ("Write", ToolCallCategory::Write),
            ("WebFetch", ToolCallCategory::Other),
            ("WebSearch", ToolCallCategory::Other),
            ("TodoWrite", ToolCallCategory::Other),
            ("unknown", ToolCallCategory::Other),
        ] {
            assert_eq!(from_name(name), expected, "{name}");
        }
    }

    #[test]
    fn mcp_tools_map_to_mcp_before_other_name_rules() {
        for name in [
            "mcp__server__read",
            "mcp_server_read",
            "mcpToolCall",
            "mcp_tool_call",
            "list_mcp_resources",
            "read_mcp_resource",
            "ListMcpResourcesTool",
            "ReadMcpResourceTool",
        ] {
            assert_eq!(from_name(name), ToolCallCategory::Mcp, "{name}");
        }
    }

    #[test]
    fn acp_kinds_map_to_normalized_categories() {
        for (kind, expected) in [
            ("execute", Some(ToolCallCategory::Shell)),
            ("read", Some(ToolCallCategory::Read)),
            ("search", Some(ToolCallCategory::Read)),
            ("edit", Some(ToolCallCategory::Edit)),
            ("delete", Some(ToolCallCategory::Edit)),
            ("move", Some(ToolCallCategory::Edit)),
            ("fetch", Some(ToolCallCategory::Other)),
            ("think", Some(ToolCallCategory::Other)),
            ("other", None),
            ("unrecognized", None),
        ] {
            assert_eq!(from_acp_kind(kind), expected, "{kind}");
        }
    }
}
