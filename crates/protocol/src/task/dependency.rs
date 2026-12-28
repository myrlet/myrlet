use serde::{Deserialize, Deserializer, Serialize};

use crate::id::TaskId;

/// When a declared sibling dependency is satisfied (`task-model.md#submission-and-readiness`).
///
/// `finished` waits for the prerequisite Task to finish; `idle` waits for a durable Round
/// settled with reason `idle` or for the prerequisite to finish.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum DependencyCondition {
    #[default]
    Finished,
    Idle,
}

wire_tokens! {
    DependencyCondition {
        Finished => "finished",
        Idle => "idle",
    }
}

/// One reference to a Task on the wire.
///
/// A submitted Task names a canonical Hub [`TaskId`]; inside a Task Bundle, parent and
/// sibling dependency references may instead name a bundle-local `clientRef`. Both use the
/// same JSON string shape and are resolved before persistence.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TaskReference {
    TaskId(TaskId),
    ClientRef(String),
}

impl TaskReference {
    pub fn as_str(&self) -> &str {
        match self {
            Self::TaskId(id) => id.as_str(),
            Self::ClientRef(reference) => reference,
        }
    }
}

impl Serialize for TaskReference {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for TaskReference {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(match TaskId::new(&raw) {
            Ok(id) => Self::TaskId(id),
            Err(_) => Self::ClientRef(raw),
        })
    }
}

impl std::fmt::Display for TaskReference {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl AsRef<str> for TaskReference {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// One declared sibling dependency and the condition that satisfies it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(
    rename_all = "camelCase",
    deny_unknown_fields,
    bound(serialize = "R: Serialize", deserialize = "R: Deserialize<'de>")
)]
pub struct Dependency<R = TaskId> {
    pub task_id: R,
    /// Omitted means `finished`, preserving the original dependency contract.
    #[serde(default)]
    pub condition: DependencyCondition,
}

impl Dependency<TaskId> {
    pub fn finished(task_id: TaskId) -> Self {
        Self {
            task_id,
            condition: DependencyCondition::Finished,
        }
    }

    pub fn idle(task_id: TaskId) -> Self {
        Self {
            task_id,
            condition: DependencyCondition::Idle,
        }
    }
}

impl<R: std::fmt::Display> std::fmt::Display for Dependency<R> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.condition {
            DependencyCondition::Finished => write!(formatter, "{}", self.task_id),
            DependencyCondition::Idle => write!(formatter, "{} (idle)", self.task_id),
        }
    }
}
