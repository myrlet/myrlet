//! Space Chat command resolution (`chat post` and `chat list`).

use protocol::{InboxChoice, InboxDecision, SpaceMessageCursor};

use super::super::verb::ChatVerb;
use super::super::{usage, ChatCommand, ChatListCommand, ChatPostCommand, Command};
use crate::CliError;

pub(super) fn resolve(command: ChatVerb) -> Result<Command, CliError> {
    match command {
        ChatVerb::Post {
            space,
            from_task,
            message,
            intent,
            choices,
            idempotency_key,
        } => {
            let decision = parse_decision(intent.as_deref(), choices)?;
            Ok(Command::Chat(ChatCommand::Post(ChatPostCommand {
                space_id: space,
                request: protocol::CreateSpaceMessageRequest {
                    markdown: message,
                    from_task_id: from_task,
                    decision,
                },
                idempotency_key,
            })))
        }
        ChatVerb::List {
            space,
            limit,
            before,
        } => {
            let before = before
                .map(|raw| {
                    SpaceMessageCursor::decode(&raw)
                        .ok_or_else(|| usage("--before is not a Space Chat cursor this Hub issued"))
                })
                .transpose()?;
            Ok(Command::Chat(ChatCommand::List(ChatListCommand {
                space_id: space,
                limit,
                before,
            })))
        }
    }
}

fn parse_decision(
    intent: Option<&str>,
    choices: Vec<String>,
) -> Result<Option<InboxDecision>, CliError> {
    match intent.unwrap_or("notice") {
        "notice" => {
            if !choices.is_empty() {
                return Err(usage("--choice requires --intent decision"));
            }
            Ok(None)
        }
        "decision" => {
            let choices = choices
                .into_iter()
                .map(parse_choice)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Some(InboxDecision { choices }))
        }
        other => Err(usage(format!(
            "--intent must be notice or decision, got {other:?}"
        ))),
    }
}

fn parse_choice(raw: String) -> Result<InboxChoice, CliError> {
    let (id, label) = raw
        .split_once('=')
        .filter(|(id, label)| !id.trim().is_empty() && !label.trim().is_empty())
        .ok_or_else(|| usage("--choice must use nonblank ID=LABEL"))?;
    Ok(InboxChoice {
        id: id.to_owned(),
        label: label.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_decision_validates_intent_and_choices_without_panicking() {
        assert!(parse_decision(Some("notice"), Vec::new())
            .unwrap()
            .is_none());
        assert!(parse_decision(Some("notice"), vec!["a=A".into()]).is_err());

        let decision = parse_decision(Some("decision"), vec!["go=Go now".into()])
            .unwrap()
            .expect("a decision");
        assert_eq!(decision.choices.len(), 1);
        assert_eq!(decision.choices[0].id, "go");
        assert_eq!(decision.choices[0].label, "Go now");

        assert!(parse_decision(Some("decision"), vec!["missing-label".into()]).is_err());
        let Err(CliError::Usage(message)) = parse_decision(Some("other"), Vec::new()) else {
            panic!("expected a usage error");
        };
        assert!(message.contains("--intent"), "{message}");
    }
}
