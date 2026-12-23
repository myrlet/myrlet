//! Standalone Schedules: a stored Task Definition template with its next trigger time, an
//! optional repeat interval, and an enabled state (`hub-api.md#schedules`).
//!
//! A Schedule is not a Draft or a Task. When due, the Scheduler transactionally creates a
//! normal Task from the template and records a durable per-occurrence identity, so restart
//! or concurrent due scans cannot create duplicate Tasks for one occurrence.

use serde::{Deserialize, Serialize};

use crate::id::{ScheduleId, WorkerId};
use crate::task::TaskDefinition;

/// Maximum Schedule display-name length in characters.
pub const MAX_SCHEDULE_NAME_CHARS: usize = 256;
/// Maximum accepted repeat interval in seconds.
pub const MAX_SCHEDULE_INTERVAL_SECONDS: i64 = 365 * 24 * 60 * 60;
/// Maximum due Schedules checked by one bounded scan page.
pub const MAX_DUE_SCHEDULES: usize = 32;

/// One standalone Schedule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    pub id: ScheduleId,
    pub name: String,
    /// The Task Definition template copied onto each created Task.
    pub definition: TaskDefinition,
    /// The next occurrence instant in UTC Unix milliseconds; `null` when no further
    /// occurrence is pending (a consumed one-shot or a paused schedule with no next time).
    pub next_trigger_at_ms: Option<i64>,
    /// Optional fixed repeat interval in whole seconds.
    pub repeat_every_seconds: Option<i64>,
    /// Whether the due scan may fire this Schedule.
    pub enabled: bool,
    /// Provenance of the creating principal: `null` when created by Admin.
    pub created_by_worker_id: Option<WorkerId>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// `POST /v1/schedules` request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateScheduleRequest {
    pub name: String,
    pub definition: TaskDefinition,
    pub next_trigger_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat_every_seconds: Option<i64>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

fn default_enabled() -> bool {
    true
}

impl CreateScheduleRequest {
    /// Validate name, definition, trigger instant, and interval bounds.
    pub fn validate(&self) -> Result<(), ScheduleValidationError> {
        validate_name(&self.name)?;
        self.definition
            .validate_schedule()
            .map_err(|error| ScheduleValidationError::Definition(error.to_string()))?;
        if self.next_trigger_at_ms < 0 {
            return Err(ScheduleValidationError::InvalidNextTrigger);
        }
        if let Some(seconds) = self.repeat_every_seconds {
            if !(1..=MAX_SCHEDULE_INTERVAL_SECONDS).contains(&seconds) {
                return Err(ScheduleValidationError::InvalidInterval);
            }
            if self
                .next_trigger_at_ms
                .checked_add(seconds.saturating_mul(1_000))
                .is_none()
            {
                return Err(ScheduleValidationError::InvalidInterval);
            }
        }
        Ok(())
    }
}

/// `PATCH /v1/schedules/{id}` request: an absent field leaves the stored value unchanged;
/// `repeatEverySeconds: null` clears the interval, and `nextTriggerAtMs: null` clears the
/// next occurrence.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateScheduleRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition: Option<TaskDefinition>,
    #[serde(
        default,
        deserialize_with = "crate::api::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub next_trigger_at_ms: Option<Option<i64>>,
    #[serde(
        default,
        deserialize_with = "crate::api::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub repeat_every_seconds: Option<Option<i64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

impl UpdateScheduleRequest {
    /// Validate every present field and require at least one change.
    pub fn validate(&self) -> Result<(), ScheduleValidationError> {
        if self.name.is_none()
            && self.definition.is_none()
            && self.next_trigger_at_ms.is_none()
            && self.repeat_every_seconds.is_none()
            && self.enabled.is_none()
        {
            return Err(ScheduleValidationError::EmptyUpdate);
        }
        if let Some(name) = &self.name {
            validate_name(name)?;
        }
        if let Some(definition) = &self.definition {
            definition
                .validate_schedule()
                .map_err(|error| ScheduleValidationError::Definition(error.to_string()))?;
        }
        if let Some(Some(at)) = self.next_trigger_at_ms {
            if at < 0 {
                return Err(ScheduleValidationError::InvalidNextTrigger);
            }
        }
        if let Some(Some(seconds)) = self.repeat_every_seconds {
            if !(1..=MAX_SCHEDULE_INTERVAL_SECONDS).contains(&seconds) {
                return Err(ScheduleValidationError::InvalidInterval);
            }
        }
        Ok(())
    }
}

/// `GET /v1/schedules` response: the Schedule catalog, ID-ordered.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleListResponse {
    pub schedules: Vec<Schedule>,
}

/// `DELETE /v1/schedules/{id}` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteScheduleResponse {
    pub id: ScheduleId,
    pub removed: bool,
}

/// `schedule.changed { id, removed }` event payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleChangedPayload {
    pub id: ScheduleId,
    pub removed: bool,
}

/// Rejection reasons for an invalid Schedule request.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScheduleValidationError {
    #[error("schedule name must not be empty")]
    EmptyName,
    #[error("schedule name exceeds the maximum length")]
    NameTooLong,
    #[error("schedule definition is invalid: {0}")]
    Definition(String),
    #[error("nextTriggerAtMs must be a nonnegative UTC Unix millisecond instant")]
    InvalidNextTrigger,
    #[error("repeatEverySeconds must be between 1 and {MAX_SCHEDULE_INTERVAL_SECONDS}")]
    InvalidInterval,
    #[error("schedule update must change at least one field")]
    EmptyUpdate,
}

fn validate_name(name: &str) -> Result<(), ScheduleValidationError> {
    if name.trim().is_empty() {
        return Err(ScheduleValidationError::EmptyName);
    }
    if name.chars().count() > MAX_SCHEDULE_NAME_CHARS {
        return Err(ScheduleValidationError::NameTooLong);
    }
    Ok(())
}
