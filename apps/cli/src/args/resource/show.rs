//! `show` and `delete` resolution over typed locators.

use super::super::locator::Target;
use super::super::{usage, DeleteCommand, ShowCommand};
use super::helpers::unsupported;
use crate::CliError;

pub(crate) fn show(
    target: Target,
    round: Option<u32>,
    grants: bool,
    revisions: bool,
    revision: Option<u64>,
) -> Result<ShowCommand, CliError> {
    if !matches!(target, Target::Document(_)) {
        if revisions {
            return Err(usage("--revisions applies only when showing a doc:<id>"));
        }
        if revision.is_some() {
            return Err(usage("--revision applies only when showing a doc:<id>"));
        }
    }
    Ok(match (target, round) {
        (Target::Task(id), Some(number)) if !grants => ShowCommand::Round { id, number },
        (Target::Task(id), None) if !grants => ShowCommand::Task { id },
        (Target::Task(_), _) if grants => {
            return Err(usage("--grants applies only to space:<id>"))
        }
        (_, Some(_)) => return Err(usage("--round applies only when showing a Task")),
        (Target::Message(id), None) if !grants => ShowCommand::Message { id },
        (Target::Worker(id), None) if !grants => ShowCommand::Worker { id },
        (Target::Space(id), None) if grants => ShowCommand::SpaceGrants { id },
        (Target::Space(id), None) => ShowCommand::Space { id },
        (Target::Prompt(id), None) if !grants => ShowCommand::Prompt { id },
        (Target::Document(id), None) if !grants => ShowCommand::Document {
            id,
            revisions,
            revision,
        },
        (Target::Role(name), None) if !grants => ShowCommand::Role { name },
        (Target::Schedule(id), None) if !grants => ShowCommand::Schedule { id },
        (Target::Webhook(id), None) if !grants => ShowCommand::Webhook { id },
        (Target::Policy, None) if !grants => ShowCommand::Policy,
        (Target::Settings, None) if !grants => ShowCommand::Settings,
        (Target::WorkerConfig, None) if !grants => ShowCommand::WorkerConfig,
        (_, None) if grants => return Err(usage("--grants applies only to space:<id>")),
        (other, None) => {
            return Err(unsupported(
                "show",
                &other,
                "<task-id>, message:<id>, worker:<id>, space:<id>, prompt:<id>, role:<name>, doc:<id>, schedule:<id>, webhook:<id>, policy, settings, or worker-config",
            ))
        }
    })
}

pub(crate) fn delete(
    target: Target,
    idempotency_key: Option<String>,
) -> Result<DeleteCommand, CliError> {
    if idempotency_key.is_some() && !matches!(&target, Target::Schedule(_)) {
        return Err(usage(
            "--idempotency-key applies only to `delete schedule:<id>`",
        ));
    }
    Ok(match target {
        Target::Space(id) => DeleteCommand::Space { id },
        Target::Prompt(id) => DeleteCommand::Prompt { id },
        Target::Role(name) => DeleteCommand::Role { name },
        Target::Capability(name) => DeleteCommand::Capability { name },
        Target::Schedule(id) => DeleteCommand::Schedule {
            id,
            idempotency_key,
        },
        Target::Webhook(id) => DeleteCommand::Webhook { id },
        Target::EventSubscription(id) => DeleteCommand::EventSubscription { id },
        other => {
            return Err(unsupported(
                "delete",
                &other,
                "space:<id>, prompt:<id>, role:<name>, capability:<name>, schedule:<id>, webhook:<id>, or event-subscription:<id>",
            ))
        }
    })
}
