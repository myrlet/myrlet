//! Typed locators and the protocol value rules clap applies while parsing.
//!
//! A bare target is a Task ID; a prefix selects another resource. Each locator is validated
//! with its protocol rule during parsing, so a malformed ID is a usage error before any
//! request is built.

use clap::builder::{PossibleValuesParser, TypedValueParser};

/// One classified, validated command target.
#[derive(Debug, Clone)]
pub enum Target {
    Task(String),
    Message(String),
    Worker(String),
    Space(String),
    Prompt(String),
    Document(String),
    Role(String),
    Capability(String),
    Schedule(String),
    Webhook(String),
    EventSubscription(String),
    WorkerConfig,
    CredentialIssue,
    Credential(String),
    Policy,
    Settings,
    WebToken,
    Password,
}

impl std::str::FromStr for Target {
    type Err = String;

    /// Classify and validate one target token. A token without a known prefix is a Task ID.
    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.split_once(':') {
            Some(("message", id)) if protocol::is_message_id(id) => {
                Ok(Self::Message(id.to_owned()))
            }
            Some(("message", _)) => Err("expected message:msg_<32 lowercase hex digits>".into()),
            Some(("worker", id)) => worker_id(id).map(Self::Worker),
            Some(("space", id)) => space_id(id).map(Self::Space),
            Some(("prompt", id)) => prompt_id(id).map(Self::Prompt),
            Some(("doc", id)) => document_id(id).map(Self::Document),
            Some(("role", name)) => role_name(name).map(Self::Role),
            Some(("capability", name)) => capability_name(name).map(Self::Capability),
            Some(("schedule", id)) => schedule_id(id).map(Self::Schedule),
            Some(("webhook", id)) => webhook_id(id).map(Self::Webhook),
            Some(("event-subscription", id)) => {
                event_subscription_id(id).map(Self::EventSubscription)
            }
            Some(("credential", id)) => short_token("credential ID", id).map(Self::Credential),
            _ => match raw {
                "credential" => Ok(Self::CredentialIssue),
                "policy" => Ok(Self::Policy),
                "settings" => Ok(Self::Settings),
                "webtoken" => Ok(Self::WebToken),
                "worker-config" => Ok(Self::WorkerConfig),
                "password" => Ok(Self::Password),
                _ => task_id(raw).map(Self::Task),
            },
        }
    }
}

impl Target {
    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Task(_) => "Task",
            Self::Message(_) => "message",
            Self::Worker(_) => "Worker",
            Self::Space(_) => "Space",
            Self::Prompt(_) => "Prompt",
            Self::Document(_) => "document",
            Self::Role(_) => "Role",
            Self::Capability(_) => "capability",
            Self::Schedule(_) => "schedule",
            Self::Webhook(_) => "webhook",
            Self::EventSubscription(_) => "event-subscription",
            Self::WorkerConfig => "worker-config",
            Self::CredentialIssue => "credential",
            Self::Credential(_) => "credential",
            Self::Policy => "policy",
            Self::Settings => "settings",
            Self::WebToken => "webtoken",
            Self::Password => "password",
        }
    }
}

/// The `create` grammar additionally accepts the literal words `task`, `message`, and
/// `schedule`; no other command may treat those words as a resource identifier.
pub(super) fn create_target(raw: &str) -> Result<Target, String> {
    match raw {
        "task" | "message" => Ok(Target::Task(raw.to_owned())),
        "schedule" => Ok(Target::Schedule(raw.to_owned())),
        _ => raw.parse(),
    }
}

/// A bare Task ID for a Task-scoped argument; any other locator is refused.
pub(super) fn task_target(raw: &str) -> Result<String, String> {
    match raw.parse()? {
        Target::Task(id) => Ok(id),
        other => Err(format!(
            "expected a bare <task-id>, got a {} target",
            other.label()
        )),
    }
}

/// A canonical Task ID (16 Crockford Base32 characters).
pub(super) fn task_id(raw: &str) -> Result<String, String> {
    canonical_task(raw).map(|_| raw.to_owned())
}

/// A canonical Worker ID (16 Crockford Base32 characters).
pub(super) fn worker_id(raw: &str) -> Result<String, String> {
    canonical_worker(raw).map(|_| raw.to_owned())
}

fn space_id(raw: &str) -> Result<String, String> {
    if !protocol::is_space_id(raw) {
        return Err(format!(
            "a Space ID must be an ASCII token of at most 64 characters, got {raw:?}"
        ));
    }
    Ok(raw.to_string())
}

/// A `hub.yaml` webhook identifier (`[a-z0-9][a-z0-9._-]*`, at most 64 chars).
pub(super) fn webhook_id(raw: &str) -> Result<String, String> {
    if protocol::is_webhook_id(raw) {
        return Ok(raw.to_string());
    }
    Err(format!(
        "a webhook id must match [a-z0-9][a-z0-9._-]* and be at most 64 characters, got {raw:?}"
    ))
}

/// A deterministic MCP Events subscription id (`sub_` + 32 lowercase hex characters).
pub(super) fn event_subscription_id(raw: &str) -> Result<String, String> {
    if protocol::is_event_subscription_id(raw) {
        return Ok(raw.to_string());
    }
    Err(format!(
        "an event-subscription id must be sub_ followed by 32 lowercase hex characters, got {raw:?}"
    ))
}

/// A canonical Schedule ID (16 Crockford Base32 characters).
fn schedule_id(raw: &str) -> Result<String, String> {
    protocol::ScheduleId::new(raw)
        .map(|_| raw.to_string())
        .map_err(|_| format!("a Schedule ID must be 16 Crockford Base32 characters, got {raw:?}"))
}

/// A scoped or named Prompt ID in its canonical form.
fn prompt_id(raw: &str) -> Result<String, String> {
    protocol::PromptScope::parse(raw)
        .map(|scope| scope.id())
        .ok_or_else(|| format!("{}, got {raw:?}", protocol::PROMPT_ID_RULE))
}

/// A fixed coordinator Document ID in its canonical form.
fn document_id(raw: &str) -> Result<String, String> {
    protocol::DocumentSlot::parse(raw)
        .map(|slot| slot.id())
        .ok_or_else(|| format!("{}, got {raw:?}", protocol::DOCUMENT_ID_RULE))
}

/// A canonical Role name.
pub(super) fn role_name(raw: &str) -> Result<String, String> {
    canonical_role(raw).map(|name| name.as_str().to_owned())
}

/// An Executor instance alias with the protocol rule.
pub(super) fn executor_name(raw: &str) -> Result<String, String> {
    if !protocol::is_executor_name(raw) {
        return Err(format!(
            "an executor name must match [a-z0-9][a-z0-9-]* (at most 32 characters), got {raw:?}"
        ));
    }
    Ok(raw.to_string())
}

/// A capability name with the protocol rule.
pub(super) fn capability_name(raw: &str) -> Result<String, String> {
    if !protocol::is_capability_name(raw) {
        return Err(format!(
            "a capability name must match [a-z0-9][a-z0-9-]* (at most 32 characters), got {raw:?}"
        ));
    }
    Ok(raw.to_string())
}

/// A short ASCII token (for example a credential ID).
fn short_token(kind: &str, raw: &str) -> Result<String, String> {
    if raw.is_empty()
        || raw.len() > 128
        || !raw
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
    {
        return Err(format!("a {kind} must be a short ASCII token, got {raw:?}"));
    }
    Ok(raw.to_string())
}

/// Typed canonical value parsers for clap fields declared with protocol ID newtypes.
pub(super) fn canonical_task(raw: &str) -> Result<protocol::TaskId, String> {
    protocol::TaskId::new(raw)
        .map_err(|_| format!("a Task ID must be 16 Crockford Base32 characters, got {raw:?}"))
}

pub(super) fn canonical_worker(raw: &str) -> Result<protocol::WorkerId, String> {
    protocol::WorkerId::new(raw)
        .map_err(|_| format!("a Worker ID must be 16 Crockford Base32 characters, got {raw:?}"))
}

pub(super) fn canonical_space(raw: &str) -> Result<protocol::SpaceId, String> {
    space_id(raw).map(protocol::SpaceId::new)
}

pub(super) fn canonical_role(raw: &str) -> Result<protocol::RoleName, String> {
    protocol::RoleName::new(raw).map_err(|error| format!("{error}, got {raw:?}"))
}

pub(super) fn task_handle(raw: &str) -> Result<protocol::TaskHandle, String> {
    protocol::TaskHandle::new(raw).map_err(|error| format!("{error}, got {raw:?}"))
}

/// A value parser for one closed protocol token set; clap lists the tokens in help.
pub(super) fn tokens<T: Clone + Send + Sync + 'static>(
    values: &'static [&'static str],
    parse: fn(&str) -> Option<T>,
) -> impl TypedValueParser<Value = T> {
    PossibleValuesParser::new(values.iter().copied())
        .try_map(move |raw| parse(&raw).ok_or_else(|| format!("unsupported value {raw:?}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_targets_distinguish_invalid_ids_from_other_resources() {
        let id = "0123456789ABCDEF";
        assert_eq!(task_target(id).unwrap(), id);
        assert_eq!(
            task_target("task").unwrap_err(),
            "a Task ID must be 16 Crockford Base32 characters, got \"task\""
        );
        assert_eq!(
            task_target(&format!("worker:{id}")).unwrap_err(),
            "expected a bare <task-id>, got a Worker target"
        );
    }
}
