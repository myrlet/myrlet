//! Typed locators: classify a target token and validate its resource ID.

use super::{usage, Scanner};
use crate::CliError;

/// A typed locator: a bare target is a Task, a prefix selects another resource.
pub(super) enum Resource<'a> {
    Task(&'a str),
    Worker(&'a str),
    Space(&'a str),
    Prompt(&'a str),
    Capability(&'a str),
    Device(&'a str),
    Credential(&'a str),
    Policy,
    WebToken,
    Password,
}

impl Resource<'_> {
    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Task(_) => "Task",
            Self::Worker(_) => "Worker",
            Self::Space(_) => "Space",
            Self::Prompt(_) => "Prompt",
            Self::Capability(_) => "capability",
            Self::Device(_) => "device",
            Self::Credential(_) => "credential",
            Self::Policy => "policy",
            Self::WebToken => "webtoken",
            Self::Password => "password",
        }
    }
}

/// Classify one target token. A bare token is a Task ID.
pub(super) fn classify(target: &str) -> Resource<'_> {
    if let Some(rest) = target.strip_prefix("worker:") {
        return Resource::Worker(rest);
    }
    if let Some(rest) = target.strip_prefix("space:") {
        return Resource::Space(rest);
    }
    if let Some(rest) = target.strip_prefix("prompt:") {
        return Resource::Prompt(rest);
    }
    if let Some(rest) = target.strip_prefix("capability:") {
        return Resource::Capability(rest);
    }
    if let Some(rest) = target.strip_prefix("device:") {
        return Resource::Device(rest);
    }
    if let Some(rest) = target.strip_prefix("credential:") {
        return Resource::Credential(rest);
    }
    match target {
        "policy" => Resource::Policy,
        "webtoken" => Resource::WebToken,
        "password" => Resource::Password,
        _ => Resource::Task(target),
    }
}

/// Require a bare Task target for a Task-scoped command.
pub(super) fn task_target(raw: &str) -> Result<String, CliError> {
    match classify(raw) {
        Resource::Task(id) => Ok(id.to_string()),
        other => Err(CliError::Usage(format!(
            "expected a bare <task-id>, got a {} target {:?}",
            other.label(),
            raw
        ))),
    }
}

/// Consume a leading target token, allowing global flags first (`show --json <target>`).
pub(super) fn take_target(scanner: &mut Scanner, missing: &str) -> Result<String, CliError> {
    // `leading_globals` also records `--help`; an error here is converted to Help by the
    // top-level parser, so the exact message does not matter on that path.
    if scanner.leading_globals() {
        return Err(usage(missing));
    }
    scanner.take_token().ok_or_else(|| usage(missing))
}

/// A typed command/target pair that does not exist.
pub(super) fn unsupported(command: &str, target: &str, accepted: &str) -> CliError {
    usage(format!(
        "`{command}` does not accept a {target} target; expected {accepted}"
    ))
}

/// Build the error for a Hub-local Root operation that omitted `--local`.
pub(super) fn require_local(command: &str) -> CliError {
    usage(format!(
        "{command} is a Hub-local Root operation and requires --local; run it on the Hub host as the OS administrator"
    ))
}

/// Validate a canonical Worker ID (``wkr_`` + 12 Crockford Base32 characters).
pub(super) fn worker_id(raw: &str) -> Result<String, CliError> {
    let id = protocol::WorkerId::new(raw);
    if !id.is_canonical() {
        return Err(usage(format!(
            "a Worker ID must be wkr_ + 12 Crockford Base32 characters, got {raw:?}"
        )));
    }
    Ok(id.as_str().to_string())
}

/// Validate a Space ID with the protocol rule.
pub(super) fn space_id(raw: &str) -> Result<String, CliError> {
    if !protocol::is_space_id(raw) {
        return Err(usage(format!(
            "a Space ID must be an ASCII token of at most 64 characters, got {raw:?}"
        )));
    }
    Ok(raw.to_string())
}

/// Validate a Prompt ID and return its canonical form.
pub(super) fn prompt_id(raw: &str) -> Result<String, CliError> {
    protocol::PromptScope::parse(raw)
        .map(|scope| scope.id())
        .ok_or_else(|| {
            usage(format!(
                "a Prompt ID must be hub, space:<space-id>, or worker:<worker-id>, got {raw:?}"
            ))
        })
}

/// Validate a capability name with the protocol rule.
pub(super) fn capability_name(raw: &str) -> Result<String, CliError> {
    if !protocol::is_capability_name(raw) {
        return Err(usage(format!(
            "a capability name must match [a-z0-9][a-z0-9-]* (at most 32 characters), got {raw:?}"
        )));
    }
    Ok(raw.to_string())
}

/// Validate a short ASCII token (a device request ID or credential ID).
pub(super) fn short_token(kind: &str, raw: &str) -> Result<String, CliError> {
    if raw.is_empty()
        || raw.len() > 128
        || !raw
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
    {
        return Err(usage(format!(
            "a {kind} must be a short ASCII token, got {raw:?}"
        )));
    }
    Ok(raw.to_string())
}
