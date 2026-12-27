use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize};
use thiserror::Error;

pub const MAX_TASK_HANDLE_CHARS: usize = 32;
/// Handles that would shadow reserved Space Chat routing names.
pub const RESERVED_TASK_HANDLES: &[&str] = &["owner", "admin", "all", "task"];

/// Validation failure for a Task handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct InvalidTaskHandle(&'static str);

/// Whether `raw` is a syntactically valid Task handle, without checking reserved words.
pub fn is_task_handle_format(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    let Some(&last) = bytes.last() else {
        return false;
    };
    bytes.len() <= MAX_TASK_HANDLE_CHARS
        && first.is_ascii_alphanumeric()
        && last.is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

/// Whether `raw` is a valid, non-reserved readable Task handle.
pub fn is_task_handle(raw: &str) -> bool {
    is_task_handle_format(raw) && !RESERVED_TASK_HANDLES.contains(&raw)
}

/// A validated readable Task handle.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TaskHandle(String);

impl TaskHandle {
    pub fn new(value: impl AsRef<str>) -> Result<Self, InvalidTaskHandle> {
        let value = value.as_ref();
        if !is_task_handle_format(value) {
            return Err(InvalidTaskHandle(
                "task handle must be 1-32 lowercase ASCII letters, digits, or hyphens, starting and ending with a letter or digit",
            ));
        }
        if RESERVED_TASK_HANDLES.contains(&value) {
            return Err(InvalidTaskHandle("task handle is reserved"));
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TaskHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl AsRef<str> for TaskHandle {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl FromStr for TaskHandle {
    type Err = InvalidTaskHandle;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl TryFrom<String> for TaskHandle {
    type Error = InvalidTaskHandle;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl Serialize for TaskHandle {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for TaskHandle {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::new(raw)
            .map_err(|error| serde::de::Error::custom(format!("invalid `handle`: {error}")))
    }
}
