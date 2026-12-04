//! The strict two-method Harness Adapter contract: `submit` and `cancel` only.
//! Capability probing, validation, inspection, reconciliation, reattach, resume, and
//! interactive steering/input are deliberately absent (`harness-integration.md`).

use crate::task_store::TaskPaths;
use async_trait::async_trait;
use myrlet_protocol::ExecutorKind;
use myrlet_protocol::{CancelState, TaskDefinition};
use myrlet_protocol::{ExecutionRef, TaskId};
use std::path::{Path, PathBuf};
use std::time::Duration;
use thiserror::Error;
use tokio::sync::mpsc::Sender;

pub mod harness;
pub mod process;
pub mod runner;

/// Capacity of the bounded end-of-handling channel.
///
/// Derivation: the runtime holds at most one adapter execution per Slot, and a Worker is
/// capped at `MAX_SLOTS` (256) Slots. Recovery may re-adopt one execution per retained Task
/// before any new claim, and retained Task IDs are themselves bounded by the same Slot
/// ceiling (a non-terminal Task occupies a Slot). Two events per execution leaves headroom
/// for the exit handler briefly lagging a burst of simultaneous exits, so nothing is dropped
/// and producers never block on a consumer that is merely a tick behind.
pub const EXIT_CHANNEL_CAPACITY: usize = 2 * myrlet_protocol::MAX_SLOTS as usize;

/// Safe bound for the single startup-prompt argv value. Linux commonly caps one argument
/// at 128 KiB (`MAX_ARG_STRLEN`) on 4 KiB-page systems; this leaves headroom while staying
/// above the 64 KiB Task prompt limit.
pub const MAX_STARTUP_PROMPT_BYTES: usize = 112 * 1024;

/// One claimed Task handed to an Adapter, with its private per-Task directory and the exact
/// startup prompt the runtime also records as Activity `seq 0`.
#[derive(Debug, Clone)]
pub struct SubmitRequest {
    pub task_id: TaskId,
    pub task: TaskDefinition,
    /// `worker/tasks/<taskId>/`; the Harness writes `progress.json` and `result.md` here.
    pub task_dir: PathBuf,
    pub executor_kind: ExecutorKind,
    /// The exact startup prompt; the adapter passes it and Activity `seq 0` is identical.
    pub startup_prompt: String,
    /// The live Worker connection settings for Myrlet CLI calls in the Harness.
    pub hub_url: Option<String>,
    pub hub_ca_file: Option<PathBuf>,
}

/// The generic Harness Adapter surface: submit one Task, cancel one execution.
#[async_trait]
pub trait ExecutorAdapter: Send + Sync {
    /// Start handling one Task. `on_exit` fires once when handling ends locally.
    ///
    /// The channel is bounded: a producer that cannot get capacity must wait for it, never
    /// drop an end-of-handling event.
    async fn submit(
        &self,
        req: SubmitRequest,
        on_exit: Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError>;

    /// Signal the backend and relay its answer without claiming physical termination.
    async fn cancel(&self, execution_ref: &ExecutionRef) -> CancelState;
}

/// Sent when the Adapter observes end of handling, so the Worker can post `/finish`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandlingEnded {
    pub task_id: TaskId,
    pub execution_ref: ExecutionRef,
}

/// How to start one execution: the command line, optional stdin prompt, output files, and
/// the Task's own execution timeout.
#[derive(Debug, Clone, Copy)]
pub struct SpawnSpec<'a> {
    pub program: &'a Path,
    pub args: &'a [String],
    /// Startup prompt handed over stdin, or `None` when stdin is `/dev/null`.
    pub stdin_prompt: Option<&'a str>,
    /// Harness stdout is captured here (a file, never a pipe).
    pub stdout_path: &'a Path,
    /// Harness stderr is captured here.
    pub stderr_path: &'a Path,
    /// Only ever the Task's `execution.timeoutSeconds`.
    pub timeout: Option<Duration>,
    pub hub_url: Option<&'a str>,
    pub hub_ca_file: Option<&'a Path>,
}

/// Local submission failure observed before any execution handle exists.
#[derive(Debug, Error)]
pub enum AdapterError {
    #[error("failed to spawn executor {executor}: {source}")]
    Spawn {
        executor: String,
        #[source]
        source: std::io::Error,
    },
}

/// The exact startup prompt: Task identification, the Task directory, the operational
/// reporting instructions from [`harness-integration.md`], the commands that read the
/// claim-captured context index and effective prompts locally, and the original Task prompt
/// verbatim.
///
/// Prompt and skill bodies are deliberately not inlined. The Harness reads the bounded
/// index and effective texts through the local `context` commands. The resulting string is
/// byte-stable and checked against the argv-safe bound so Activity `seq 0` records exactly
/// what the Harness received.
pub fn build_startup_prompt(req: &SubmitRequest) -> Result<String, StartupPromptError> {
    let task = &req.task_id;
    let dir = req.task_dir.display();
    let progress = TaskPaths::new(&req.task_dir)
        .progress_path()
        .display()
        .to_string();
    let result_path = TaskPaths::new(&req.task_dir).result_path();
    let result = result_path.display();
    let context = structured_context(req);
    let prompt = format!(
        "Myrlet Task ID: {task}\n\
Task directory: {dir}\n\
Progress file: {progress}\n\
\n\
You may report Progress. Write UTF-8 JSON to {progress}. The complete file is\n\
authoritative Progress state. After each complete write, including an estimate-only\n\
update or an empty plan, close the file and optionally notify the Worker:\n  \
myrlet progress sync {task}\n\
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
The Progress file is limited to 64 KiB and the compact report to 16 KiB.\n\
\n\
Optionally write the final Markdown result (private mode 0600, up to 64 KiB) to {result}\n\
Before exiting, run: myrlet done {task}\n\
{context}\n\
Before starting work, read the bounded context index captured by this Task's claim:\n  \
myrlet --json context show {task}\n\
Read the effective prompts in order before acting:\n  \
myrlet --json context prompts read {task}\n\
Skills are optional. Read a selected skill's SKILL.md, or a relative file inside it, with:\n  \
myrlet --json context skills read {task} <name> [path]\n\
Context and skill bodies are not repeated in this startup prompt.\n\
\n\
Task prompt:\n\
{prompt}",
        prompt = req.task.prompt,
    );
    if prompt.len() > MAX_STARTUP_PROMPT_BYTES {
        return Err(StartupPromptError::TooLong {
            actual: prompt.len(),
            max: MAX_STARTUP_PROMPT_BYTES,
        });
    }
    Ok(prompt)
}

/// The startup prompt cannot be passed as the single Harness argv element.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StartupPromptError {
    #[error("startup prompt is {actual} bytes; the maximum argv-safe size is {max}")]
    TooLong { actual: usize, max: usize },
}

/// The structured-context block appended before the Task prompt.
///
/// Myrlet never inlines or reformats `input`, `expectedOutput`, or `externalReferences`.
/// When any is present it lists only those present field names, in a fixed order, and
/// points the Harness at `myrlet --json tasks show <task-id>` for the exact stored values.
/// An empty Task context adds nothing, so the prompt is unchanged for a definition without
/// it.
fn structured_context(req: &SubmitRequest) -> String {
    let mut present = Vec::new();
    if req.task.input.is_some() {
        present.push("input");
    }
    if req.task.expected_output.is_some() {
        present.push("expectedOutput");
    }
    if !req.task.external_references.is_empty() {
        present.push("externalReferences");
    }
    if present.is_empty() {
        return String::new();
    }
    format!(
        "\n\
This Task also carries structured context: {fields}.\n\
Fetch the complete, authoritative fields with:\n  myrlet --json tasks show {task}\n",
        fields = present.join(", "),
        task = req.task_id,
    )
}
