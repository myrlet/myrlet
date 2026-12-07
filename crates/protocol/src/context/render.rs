//! Markdown rendering of the Task Context and the system-owned execution instructions.

use std::fmt::Write as _;

use crate::id::TaskId;
use crate::progress::{MAX_PROGRESS_FILE_BYTES, MAX_PROGRESS_REPORT_BYTES};
use crate::result::MAX_RESULT_BYTES;

use super::snapshot::{ContextSection, TaskContext};

/// The system-owned execution and reporting instructions of the Task section.
///
/// They come from the Worker, never from an optional Prompt, so they are present even when
/// no Prompt is configured (`harness-integration.md#task-section-instructions`).
pub(super) fn task_instructions(
    task_id: &TaskId,
    task_directory: &str,
    progress_file: &str,
    result_file: &str,
) -> String {
    let task = task_id;
    let progress = progress_file;
    let progress_kib = MAX_PROGRESS_FILE_BYTES / 1024;
    let report_kib = MAX_PROGRESS_REPORT_BYTES / 1024;
    let result_kib = MAX_RESULT_BYTES / 1024;
    format!(
        "Task directory: {task_directory}\n\
Progress file: {progress}\n\
Result file: {result_file}\n\
\n\
You may report Progress. Write UTF-8 JSON to {progress}. The complete file is\n\
authoritative Progress state. After each complete write, including an estimate-only\n\
update or an empty plan, close the file and optionally notify the Worker:\n  \
myrlet progress {task}\n\
This notification is best-effort. If the Worker is offline, its control socket is\n\
unavailable, or the command fails, continue your work normally. Do not stop, retry\n\
indefinitely, or treat Progress as failed; reconnect flushing and periodic polling\n\
recover the latest complete snapshot.\n\
\n\
Write one object with a required progress array. Each write replaces the whole\n\
report. Include the other steps when one changes. Use {{\"progress\":[]}} to report\n\
an explicitly empty plan. Example:\n\
{{\"progress\":[{{\"index\":1,\"title\":\"Build\",\"status\":\"done\",\"estimateMin\":10,\"startedAtMs\":1000,\"endedAtMs\":4000}},{{\"index\":2,\"title\":\"Test\",\"status\":\"running\",\"estimateMin\":5}},{{\"index\":3,\"title\":\"Review\",\"status\":\"skipped\",\"estimateMin\":2}}]}}\n\
\n\
Each step requires index (unique positive integer, stable across reports), title\n\
(nonblank string), status: pending (planned), running (in progress), blocked\n\
(waiting), done (completed), or skipped (will not be performed), and estimateMin.\n\
estimateMin is a positive integer number of minutes (minimum 1) estimating the\n\
step's duration, not a deadline or a timestamp. Every step, including pending and\n\
done, must provide it; revise it when that step's estimate changes. Multiple steps\n\
may be running. Optional detail is a string. startedAtMs and endedAtMs are actual\n\
observations in nonnegative Unix milliseconds: write startedAtMs when the step\n\
actually starts and endedAtMs when it actually finishes. They are never estimated,\n\
never derived from estimateMin or a target clock time, and must be nonnegative; when\n\
both exist the end must be at or after the start. Omit unknown times and never invent\n\
a completion timestamp.\n\
A local sync receipt alone does not confirm Hub storage. Send Progress only through\n\
the local Worker. Create Progress and Result files with private mode 0600. For\n\
atomic replacement, create the temporary file with mode 0600 before writing and\n\
renaming it. Do not change the umask of unrelated workspace operations.\n\
\n\
The Progress file is limited to {progress_kib} KiB and the compact report to {report_kib} KiB.\n\
\n\
Optionally write the final Markdown result (private mode 0600, up to {result_kib} KiB) to {result_file}\n\
Register a file you produced as a Deliverable Artifact with:\n  \
myrlet attach {task} <path>\n\
Register an external URL as a Deliverable Link with:\n  \
myrlet link {task} <url> [--title <title>]\n\
Before exiting, run: myrlet done {task}\n"
    )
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
        let ids: Vec<String> = definition
            .dependencies
            .iter()
            .map(|id| format!("`{id}`"))
            .collect();
        let _ = writeln!(out, "- Dependencies: {}", ids.join(", "));
    }
    if !definition.tags.is_empty() {
        let _ = writeln!(out, "- Tags: {}", definition.tags.join(", "));
    }
    if let Some(timeout) = definition.execution.timeout_seconds {
        let _ = writeln!(out, "- Timeout: {timeout} s");
    }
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
    out.push_str("\n## Execution and reporting\n\n");
    push_text(&mut out, &context.task.instructions);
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
    use super::*;
    use crate::context::{ClaimContextSnapshot, TaskContext};
    use crate::id::{SpaceId, WorkerId};
    use crate::task::TaskDefinition;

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
            worker_id: WorkerId::new("wkr_0123456789AB"),
            hub_prompt: hub.map(str::to_string),
            space_prompt: space.map(str::to_string),
            worker_prompt: worker.map(str::to_string),
        };
        TaskContext::new(
            TaskId::new("task_1"),
            &snapshot,
            definition,
            "/home/w/tasks/task_1".into(),
            "/home/w/tasks/task_1/progress.json".into(),
            "/home/w/tasks/task_1/result.md".into(),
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
        assert!(rendered.contains("- Worker: `wkr_0123456789AB`"));
        assert!(
            rendered.contains("````json"),
            "the fence outgrows inner backticks"
        );
        assert!(rendered.contains("myrlet progress task_1"));
        assert!(rendered.contains("myrlet done task_1"));
        assert!(rendered.contains("- https://example.com/pr/1"));
    }

    #[test]
    fn absent_prompts_keep_every_section_and_the_system_instructions() {
        let rendered = context(None, None, None).to_markdown();
        assert!(rendered.contains("_No Hub Prompt is set for hub._"));
        assert!(rendered.contains("_No Space Prompt is set for space:myrlet._"));
        assert!(rendered.contains("_No Worker Prompt is set for worker:wkr_0123456789AB._"));
        assert!(rendered.contains("Progress file: /home/w/tasks/task_1/progress.json"));
        assert!(rendered.contains("myrlet attach task_1 <path>"));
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
        assert!(value["task"]["instructions"]
            .as_str()
            .unwrap()
            .contains("myrlet done task_1"));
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
        assert!(rendered.contains("## Execution and reporting"));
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
                "preferredWorkerId": "wkr_PREFERREDMARKER",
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
            "wkr_PREFERREDMARKER",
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
            "wkr_PREFERREDMARKER"
        );
        assert_eq!(definition["routing"]["preferredRole"], "ROLE-MARKER");
        assert_eq!(definition["routing"]["preferredExecutorKind"], "codex");
        assert_eq!(definition["execution"]["preferredModel"], "MODEL-MARKER");
    }

    #[test]
    fn execution_parameters_render_before_the_system_instructions() {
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
        let instructions = rendered
            .find("## Execution and reporting")
            .expect("instructions heading");
        assert!(parameters < instructions);
        assert!(rendered[instructions..].contains("myrlet done task_1"));
    }
}
