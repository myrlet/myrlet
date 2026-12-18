//! Markdown rendering of the Task Context and its Worker-owned execution facts.

use std::fmt::Write as _;

use super::facts::TaskRuntimeFacts;
use super::snapshot::{ContextSection, TaskContext};

/// Worker-owned runtime facts of the Task section. Behavioral guidance lives in the three
/// scoped Prompts; these facts only identify the Round-local layout for this execution.
pub(super) fn task_runtime_facts(facts: &TaskRuntimeFacts) -> String {
    let mut out = format!(
        "Task directory: {}\n\
Rounds directory: {}\n",
        facts.task_directory, facts.rounds_directory
    );
    match (facts.round_number, &facts.progress_file) {
        (Some(number), Some(progress_file)) => {
            let _ = writeln!(out, "Current Round: {number}");
            let _ = writeln!(out, "Progress file: {progress_file}");
        }
        _ => {
            let _ = writeln!(out, "Current Round: none");
        }
    }
    let _ = writeln!(out, "Result file: {}", facts.result_file);
    out
}

/// Render the four fixed sections. Prompt and Task texts appear byte for byte.
pub(super) fn markdown(context: &TaskContext) -> String {
    let mut out = String::new();
    section(&mut out, "Hub", &context.hub);
    section(&mut out, "Space", &context.space);
    section(&mut out, "Worker", &context.worker);

    let definition = &context.task.definition;
    out.push_str("# Task\n\n");
    let _ = writeln!(out, "- Task ID: `{}`", context.task_id);
    let _ = writeln!(out, "- Title: {}", definition.title);
    let _ = writeln!(out, "- Space: `{}`", definition.space_id);
    let _ = writeln!(out, "- Worker: `{}`", context.worker_id());
    if let Some(parent) = &definition.parent_task_id {
        let _ = writeln!(out, "- Parent Task: `{parent}`");
    }
    if let Some(source) = &definition.source_task_id {
        let _ = writeln!(out, "- Source Task: `{source}`");
    }
    if !definition.dependencies.is_empty() {
        let deps: Vec<String> = definition
            .dependencies
            .iter()
            .map(|dep| format!("`{}` ({})", dep.task_id, dep.condition.as_str()))
            .collect();
        let _ = writeln!(out, "- Dependencies: {}", deps.join(", "));
    }
    if !definition.tags.is_empty() {
        let _ = writeln!(out, "- Tags: {}", definition.tags.join(", "));
    }
    if let Some(timeout) = definition.execution.timeout_seconds {
        let _ = writeln!(out, "- Timeout: {timeout} s");
    }
    let _ = writeln!(
        out,
        "- Completion policy: {}",
        definition.execution.completion_policy.as_str()
    );
    out.push_str("\n## Prompt\n\n");
    push_text(&mut out, &definition.prompt);
    if let Some(input) = &definition.input {
        json_block(&mut out, "Input", input);
    }
    if let Some(expected) = &definition.expected_output {
        json_block(&mut out, "Expected output", expected);
    }
    if !definition.external_references.is_empty() {
        out.push_str("\n## External references\n\n");
        for reference in &definition.external_references {
            let _ = writeln!(out, "- {reference}");
        }
    }
    if !definition.metadata.is_empty() {
        let metadata = serde_json::Value::Object(definition.metadata.clone());
        json_block(&mut out, "Metadata", &metadata);
    }
    if !definition.execution.parameters.is_empty() {
        let parameters = serde_json::Value::Object(definition.execution.parameters.clone());
        json_block(&mut out, "Execution parameters", &parameters);
    }
    out.push_str("\n## Execution facts\n\n");
    push_text(&mut out, &context.task.runtime_facts);
    out
}

fn section(out: &mut String, heading: &str, section: &ContextSection) {
    let _ = write!(out, "# {heading}\n\n");
    match &section.prompt {
        Some(text) => push_text(out, text),
        None => {
            let _ = writeln!(out, "_No {heading} Prompt is set for {}._", section.id);
        }
    }
    out.push('\n');
}

/// Append `text` verbatim, adding only a line terminator when it lacks one.
fn push_text(out: &mut String, text: &str) {
    out.push_str(text);
    if !text.ends_with('\n') {
        out.push('\n');
    }
}

fn json_block(out: &mut String, heading: &str, value: &serde_json::Value) {
    let body = serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string());
    let fence = fence_for(&body);
    let _ = write!(out, "\n## {heading}\n\n{fence}json\n{body}\n{fence}\n");
}

/// A backtick fence longer than any backtick run inside `body`.
fn fence_for(body: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for ch in body.chars() {
        if ch == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat(longest.max(2) + 1)
}

#[cfg(test)]
mod tests {
    use crate::context::{ClaimContextSnapshot, TaskContext, TaskRuntimeFacts};
    use crate::id::{SpaceId, TaskId, WorkerId};
    use crate::task::TaskDefinition;

    /// The relative Task directory plus a synthetic absolute prefix for assertions.
    const ROOT: &str = "/home/w/tasks/task_1";

    fn definition() -> TaskDefinition {
        serde_json::from_value(serde_json::json!({
            "title": "Review PR",
            "prompt": "TASK-MARKER: review the change",
            "spaceId": "myrlet",
            "input": {"note": "```inner```"},
            "externalReferences": ["https://example.com/pr/1"],
        }))
        .expect("definition")
    }

    fn context(hub: Option<&str>, space: Option<&str>, worker: Option<&str>) -> TaskContext {
        context_with_definition(hub, space, worker, definition())
    }

    fn context_with_definition(
        hub: Option<&str>,
        space: Option<&str>,
        worker: Option<&str>,
        definition: TaskDefinition,
    ) -> TaskContext {
        let snapshot = ClaimContextSnapshot {
            space_id: SpaceId::new("myrlet"),
            worker_id: WorkerId::new("0123456789AB0000").unwrap(),
            hub_prompt: hub.map(str::to_string),
            space_prompt: space.map(str::to_string),
            worker_prompt: worker.map(str::to_string),
        };
        TaskContext::new(
            TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            &snapshot,
            definition,
            TaskRuntimeFacts::new(ROOT.to_string(), Some(1)),
        )
    }

    /// Parse the fenced JSON block of `heading` back into a `serde_json::Value`.
    fn fenced_json(rendered: &str, heading: &str) -> Option<serde_json::Value> {
        let marker = format!("## {heading}\n\n");
        let start = rendered.find(&marker)? + marker.len();
        let mut lines = rendered[start..].lines();
        let fence = lines.next()?.strip_suffix("json").expect("json fence");
        let mut body = Vec::new();
        for line in lines {
            if line == fence {
                return Some(serde_json::from_str(&body.join("\n")).expect("fenced JSON"));
            }
            body.push(line);
        }
        panic!("unterminated {heading} block (fence {fence:?}): {body:?}");
    }

    #[test]
    fn markdown_has_four_sections_in_order_with_verbatim_prompts() {
        let hub = "HUB-MARKER\n# Space\nnot a real heading";
        let rendered =
            context(Some(hub), Some("SPACE-MARKER"), Some("WORKER-MARKER\n")).to_markdown();
        let positions: Vec<usize> = ["# Hub\n", "\n# Space\n", "\n# Worker\n", "\n# Task\n"]
            .iter()
            .map(|heading| rendered.find(heading).expect(heading))
            .collect();
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(rendered.contains(hub));
        assert!(rendered.contains("SPACE-MARKER\n"));
        assert!(rendered.contains("WORKER-MARKER\n\n# Task"));
        assert!(rendered.contains("TASK-MARKER: review the change"));
        assert!(rendered.contains("- Worker: `0123456789AB0000`"));
        assert!(
            rendered.contains("````json"),
            "the fence outgrows inner backticks"
        );
        assert!(rendered.contains("## Execution facts"));
        assert!(rendered.contains("Progress file: /home/w/tasks/task_1/rounds/1/progress.json"));
        assert!(!rendered.contains("myrlet progress"));
        assert!(!rendered.contains("myrlet done"));
        assert!(rendered.contains("- https://example.com/pr/1"));
    }

    #[test]
    fn absent_prompts_keep_every_section_and_the_system_instructions() {
        let rendered = context(None, None, None).to_markdown();
        assert!(rendered.contains("_No Hub Prompt is set for hub._"));
        assert!(rendered.contains("_No Space Prompt is set for space:myrlet._"));
        assert!(rendered.contains("_No Worker Prompt is set for worker:0123456789AB0000._"));
        assert!(rendered.contains("Progress file: /home/w/tasks/task_1/rounds/1/progress.json"));
        assert!(rendered.contains("Result file: /home/w/tasks/task_1/result.md"));
        for hidden in [
            "You may report Progress",
            "You must report Progress",
            "myrlet attach",
            "myrlet link",
            "myrlet done",
        ] {
            assert!(!rendered.contains(hidden), "{hidden}");
        }
    }

    #[test]
    fn json_and_markdown_carry_the_same_sections() {
        let context = context(Some("H"), None, Some("W"));
        let value = serde_json::to_value(&context).expect("json");
        assert_eq!(value["hub"]["id"], "hub");
        assert_eq!(value["hub"]["name"], "myrlet");
        assert_eq!(value["space"]["id"], "space:myrlet");
        assert!(value["space"]["prompt"].is_null());
        assert_eq!(value["worker"]["prompt"], "W");
        assert_eq!(value["task"]["definition"]["title"], "Review PR");
        assert!(value["task"]["runtimeFacts"]
            .as_str()
            .unwrap()
            .contains("Progress file: /home/w/tasks/task_1/rounds/1/progress.json"));
        assert!(value["task"].get("instructions").is_none());
        let round: TaskContext = serde_json::from_value(value).expect("round trip");
        assert_eq!(round, context);
    }

    #[test]
    fn execution_parameters_survive_the_json_round_trip_and_render_structurally() {
        let parameters = serde_json::json!({
            "nested": {"list": [1, 2, {"unicode": "值 `tick`", "empty": null}]},
            "backticks": "a ``` run",
            "unicode": "café ☃",
        });
        let definition: TaskDefinition = serde_json::from_value(serde_json::json!({
            "title": "Review PR",
            "prompt": "TASK-MARKER",
            "spaceId": "myrlet",
            "execution": {"parameters": parameters.clone()},
        }))
        .expect("definition");

        let context = context_with_definition(Some("H"), None, None, definition);
        let value = serde_json::to_value(&context).expect("json");
        let round: TaskContext = serde_json::from_value(value).expect("round trip");
        assert_eq!(round, context);
        assert_eq!(
            serde_json::Value::Object(round.task.definition.execution.parameters.clone()),
            parameters
        );

        let rendered = context.to_markdown();
        let parsed = fenced_json(&rendered, "Execution parameters").expect("section");
        assert_eq!(parsed, parameters);
    }

    #[test]
    fn empty_execution_parameters_omit_the_section() {
        let rendered = context(None, None, None).to_markdown();
        assert!(!rendered.contains("## Execution parameters"));
        assert!(rendered.contains("## Execution facts"));
    }

    #[test]
    fn the_effective_completion_policy_is_a_header_fact() {
        let rendered = context(None, None, None).to_markdown();
        assert!(
            rendered.contains("- Completion policy: auto\n"),
            "an omitted policy renders the effective auto: {rendered}"
        );
        let definition: TaskDefinition = serde_json::from_value(serde_json::json!({
            "title": "Review PR",
            "prompt": "TASK-MARKER",
            "spaceId": "myrlet",
            "execution": {"completionPolicy": "manual"},
        }))
        .expect("definition");
        let rendered = context_with_definition(None, None, None, definition).to_markdown();
        let policy = rendered
            .find("- Completion policy: manual\n")
            .expect("completion policy line");
        assert!(policy < rendered.find("## Prompt").expect("prompt heading"));
    }

    #[test]
    fn timeout_is_a_header_fact_only_when_present() {
        let absent = context(None, None, None).to_markdown();
        assert!(!absent.contains("- Timeout:"));

        let definition: TaskDefinition = serde_json::from_value(serde_json::json!({
            "title": "Review PR",
            "prompt": "TASK-MARKER",
            "spaceId": "myrlet",
            "execution": {"timeoutSeconds": 3600},
        }))
        .expect("definition");
        let rendered = context_with_definition(None, None, None, definition).to_markdown();
        let timeout = rendered.find("- Timeout: 3600 s\n").expect("timeout line");
        assert!(timeout < rendered.find("## Prompt").expect("prompt heading"));
    }

    #[test]
    fn hub_side_fields_stay_out_of_markdown_but_remain_in_json() {
        let definition: TaskDefinition = serde_json::from_value(serde_json::json!({
            "title": "Review PR",
            "prompt": "TASK-MARKER",
            "spaceId": "myrlet",
            "clientRef": "CLIENT-REF-MARKER",
            "routing": {
                "requiredCapabilities": ["CAP-MARKER"],
                "preferredWorkerId": "PREFERREDMARKER0",
                "preferredRole": "ROLE-MARKER",
                "preferredExecutorKind": "codex",
            },
            "execution": {"preferredModel": "MODEL-MARKER"},
        }))
        .expect("definition");
        let context = context_with_definition(None, None, None, definition);

        let rendered = context.to_markdown();
        for marker in [
            "CLIENT-REF-MARKER",
            "CAP-MARKER",
            "PREFERREDMARKER0",
            "ROLE-MARKER",
            "MODEL-MARKER",
        ] {
            assert!(!rendered.contains(marker), "{marker} leaked into Markdown");
        }

        let value = serde_json::to_value(&context).expect("json");
        let definition = &value["task"]["definition"];
        assert_eq!(definition["clientRef"], "CLIENT-REF-MARKER");
        assert_eq!(
            definition["routing"]["requiredCapabilities"][0],
            "CAP-MARKER"
        );
        assert_eq!(
            definition["routing"]["preferredWorkerId"],
            "PREFERREDMARKER0"
        );
        assert_eq!(definition["routing"]["preferredRole"], "ROLE-MARKER");
        assert_eq!(definition["routing"]["preferredExecutorKind"], "codex");
        assert_eq!(definition["execution"]["preferredModel"], "MODEL-MARKER");
    }

    #[test]
    fn execution_parameters_render_before_runtime_facts() {
        let definition: TaskDefinition = serde_json::from_value(serde_json::json!({
            "title": "Review PR",
            "prompt": "TASK-MARKER",
            "spaceId": "myrlet",
            "execution": {"parameters": {"key": "value"}},
        }))
        .expect("definition");
        let rendered = context_with_definition(None, None, None, definition).to_markdown();
        let parameters = rendered
            .find("## Execution parameters")
            .expect("parameters heading");
        let facts = rendered
            .find("## Execution facts")
            .expect("execution facts heading");
        assert!(parameters < facts);
        assert!(rendered[facts..].contains("Task directory: /home/w/tasks/task_1"));
        assert!(!rendered[facts..].contains("myrlet done"));
    }
}
