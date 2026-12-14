//! The complete claim-captured Task Context and its one local reply bound.
//!
//! The Context is built from the durable record alone — the claim snapshot and the claimed
//! `TaskDefinition` plus the Worker-local paths — so it never contacts the Hub and renders
//! identically after a restart (`context.md#context`). Admission and the control socket share
//! this builder so no Harness starts with a Context the CLI could not read.

use execution::LocalTaskRecord;
use protocol::{
    encode_reply, LocalChannelError, LocalCommand, LocalReply, TaskContext, TaskRuntimeFacts,
};

/// Build the complete Context from the record's claim snapshot, claimed definition, and the
/// versioned `worker/tasks/<taskId>` layout, naming the open Round (if any) and never a
/// Task-root Progress file.
pub(super) fn build_context(record: &LocalTaskRecord) -> Result<TaskContext, String> {
    let snapshot = record
        .claim_context_snapshot
        .as_ref()
        .ok_or("this Task has no claim-captured context snapshot")?;
    let definition = record
        .task_definition
        .clone()
        .ok_or("this Task has no claim-captured definition")?;
    let facts = TaskRuntimeFacts::new(
        record.task_dir.display().to_string(),
        record.open_round().map(|round| round.number),
    );
    Ok(TaskContext::new(
        record.task_id.clone(),
        snapshot,
        definition,
        facts,
    ))
}

/// Build the accepted `context` reply, rejecting it explicitly when the complete serialized
/// line exceeds the local reply bound. A partial Context is never returned.
pub(super) fn context_reply(
    command: &LocalCommand,
    context: TaskContext,
) -> Result<LocalReply, String> {
    let reply = LocalReply {
        context: Some(Box::new(context)),
        ..LocalReply::accepted(command, "complete claim-captured context")
    };
    match encode_reply(&reply) {
        Ok(_) => Ok(reply),
        Err(LocalChannelError::ReplyTooLarge { size, limit }) => Err(format!(
            "the complete Context is {size} bytes, exceeding the {limit}-byte local reply limit"
        )),
        Err(error) => Err(format!(
            "the complete Context could not be encoded: {error}"
        )),
    }
}

/// The same bound check admission applies before launching a Harness.
pub(super) fn context_fits(context: &TaskContext) -> Result<(), String> {
    let command = LocalCommand::Context {
        task_id: context.task_id.clone(),
    };
    context_reply(&command, context.clone()).map(|_| ())
}
