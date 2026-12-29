//! Watch cross-field validation and command resolution.

use super::super::verb::WatchArgs;
use super::super::{task, usage, Command};
use crate::CliError;

pub(super) fn resolve(args: WatchArgs) -> Result<Command, CliError> {
    let WatchArgs {
        task_ids,
        limit,
        until,
        space,
        round,
        after,
        after_event,
        epoch,
        timeout,
    } = args;
    task::distinct(&task_ids)?;
    let until = until.as_deref();
    let inbox_wait = matches!(until, Some("inbox" | "any"));
    let attention_wait = until == Some("attention");
    if inbox_wait && !task_ids.is_empty() {
        return Err(usage(
            "--until inbox and --until any do not accept Task IDs",
        ));
    }
    if attention_wait && !task_ids.is_empty() {
        return Err(usage("--until attention does not accept Task IDs"));
    }
    if space.is_some() && !attention_wait {
        return Err(usage("--space applies only to --until attention"));
    }
    if after.is_some() && !inbox_wait {
        return Err(usage(
            "--after applies only to --until inbox or --until any",
        ));
    }
    if epoch.is_some() && after_event.is_none() {
        return Err(usage("--epoch requires --after-event"));
    }
    if let Some(epoch) = &epoch {
        if epoch.trim().is_empty() || epoch.len() > 128 || epoch.chars().any(char::is_control) {
            return Err(usage(
                "--epoch must be a nonblank 1-128 byte identifier without control characters",
            ));
        }
    }
    if after_event.is_some() {
        let resume_wait = matches!(until, Some("attention" | "settled" | "any"));
        if !task_ids.is_empty() || round.is_some() || (!resume_wait && until.is_some()) {
            return Err(usage(
                "--after-event applies only to the global stream or --until attention, --until settled, or --until any",
            ));
        }
    }
    if task_ids.is_empty() && timeout.is_some() && until.is_none() && round.is_none() {
        return Err(usage(
            "--timeout requires a Task ID or an --until/--round wait condition",
        ));
    }
    let inbox_after = match after.as_deref() {
        Some(raw) => Some(
            protocol::InboxCursor::decode(raw)
                .ok_or_else(|| usage("--after is not an Inbox cursor this Hub issued"))?,
        ),
        None => None,
    };
    Ok(Command::Watch {
        limit,
        targets: task_ids,
        until_idle: until == Some("idle"),
        until_settled: until == Some("settled"),
        until_inbox: until == Some("inbox"),
        until_any: until == Some("any"),
        until_attention: attention_wait,
        space,
        inbox_after,
        after_event,
        epoch,
        round,
        timeout_seconds: timeout,
    })
}
