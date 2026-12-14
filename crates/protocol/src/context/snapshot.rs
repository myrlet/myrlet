//! The immutable claim snapshot and the complete Task Context built from it.

use serde::{Deserialize, Serialize};

use crate::id::{SpaceId, TaskId, WorkerId};
use crate::task::TaskDefinition;

use super::facts::TaskRuntimeFacts;
use super::prompt::PromptScope;

/// Fixed bound on the serialized claim snapshot plus the serialized `TaskDefinition`,
/// checked by the Hub before the first claim commits. It leaves room for the Worker-local
/// facts within the 256 KiB local reply.
pub const MAX_CONTEXT_BYTES: usize = 192 * 1024;

/// The three scoped Prompt texts captured by the first committed claim.
///
/// The scope IDs follow from `spaceId` and `workerId`; an absent text means the scope had
/// no Prompt at claim time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClaimContextSnapshot {
    pub space_id: SpaceId,
    pub worker_id: WorkerId,
    pub hub_prompt: Option<String>,
    pub space_prompt: Option<String>,
    pub worker_prompt: Option<String>,
}

/// One scoped section of the Context: the Prompt ID, its name, and its text if any.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextSection {
    pub id: String,
    pub name: String,
    pub prompt: Option<String>,
}

impl ContextSection {
    fn new(scope: PromptScope, prompt: Option<String>) -> Self {
        Self {
            id: scope.id(),
            name: scope.name(),
            prompt,
        }
    }
}

/// The Task section: the claimed definition plus system-owned execution facts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextTask {
    pub definition: TaskDefinition,
    pub task_directory: String,
    /// The open Round's Progress file; `null` before a Round opens, so a stale write cannot
    /// be attributed to a later Round.
    pub progress_file: Option<String>,
    /// The one Task-wide Markdown Result file, maintained across Rounds.
    pub result_file: String,
    /// Worker-owned runtime facts (Markdown), never behavioral policy.
    pub runtime_facts: String,
}

/// The complete Context returned by `myrlet context <task-id>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskContext {
    pub task_id: TaskId,
    pub hub: ContextSection,
    pub space: ContextSection,
    pub worker: ContextSection,
    pub task: ContextTask,
}

impl TaskContext {
    /// Combine the claim snapshot, the claimed definition, and the Worker-local layout.
    pub fn new(
        task_id: TaskId,
        snapshot: &ClaimContextSnapshot,
        definition: TaskDefinition,
        facts: TaskRuntimeFacts,
    ) -> Self {
        let runtime_facts = super::render::task_runtime_facts(&facts);
        Self {
            hub: ContextSection::new(PromptScope::Hub, snapshot.hub_prompt.clone()),
            space: ContextSection::new(
                PromptScope::Space(snapshot.space_id.clone()),
                snapshot.space_prompt.clone(),
            ),
            worker: ContextSection::new(
                PromptScope::Worker(snapshot.worker_id.clone()),
                snapshot.worker_prompt.clone(),
            ),
            task: ContextTask {
                definition,
                task_directory: facts.task_directory,
                progress_file: facts.progress_file,
                result_file: facts.result_file,
                runtime_facts,
            },
            task_id,
        }
    }

    /// The default Markdown rendering: `# Hub`, `# Space`, `# Worker`, `# Task`.
    pub fn to_markdown(&self) -> String {
        super::render::markdown(self)
    }

    /// The claiming Worker, derived from its section's Prompt ID.
    pub fn worker_id(&self) -> &str {
        self.worker
            .id
            .strip_prefix("worker:")
            .unwrap_or(&self.worker.id)
    }
}
