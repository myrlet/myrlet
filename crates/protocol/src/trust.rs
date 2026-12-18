//! Worker approval, permission tiers, Worker attributes, and the Hub trust policy
//! (`authorization.md`).
//!
//! There is no configuration review: inventory changes arrive only by reconnect through
//! `worker.hello`, with no revision, Apply step, or pause-until-ack.

use serde::{Deserialize, Serialize};

use crate::id::WorkerId;

/// Maximum accepted Worker display `name` length in characters.
pub const MAX_WORKER_NAME_CHARS: usize = 64;
/// Effective trust state of one enrolled Worker.
///
/// A revoked credential is reported as `revoked`; otherwise the stored approval
/// decision is `pending` or `approved`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerApprovalStatus {
    Pending,
    Approved,
    Revoked,
}

/// Server-controlled permission tier of a Worker principal (`authorization.md`).
///
/// Only these two tiers can be stored on a Worker; the Admin principal is a
/// separate identity authenticated by the Hub Admin token.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionTier {
    /// Execute claimed Tasks and read one-hop related-Task summaries.
    #[default]
    Worker,
    /// Global Task coordination plus read-only Worker operational and reported Task
    /// runtime observability.
    Owner,
}

impl PermissionTier {
    /// Whether this tier may coordinate any Task and read global control-plane state.
    pub fn is_global(self) -> bool {
        matches!(self, Self::Owner)
    }
}

wire_tokens! {
    PermissionTier {
        Worker => "worker",
        Owner => "owner",
    }
}

/// `PATCH /v1/workers/{id}` request; omitted fields retain their stored values.
///
/// Admin only. `name` is a Worker attribute; `permissionTier` cannot be `admin`,
/// which has no Worker representation. `draining` is the Hub-side operational switch
/// that refuses new claims for the Worker without affecting its existing Tasks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerUpdateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_tier: Option<PermissionTier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draining: Option<bool>,
}

impl WorkerUpdateRequest {
    /// Validate the present attribute bounds before persistence.
    pub fn validate(&self) -> Result<(), WorkerAttributeError> {
        if let Some(name) = &self.name {
            if name.trim().is_empty() || name.chars().count() > MAX_WORKER_NAME_CHARS {
                return Err(WorkerAttributeError::InvalidName);
            }
        }
        Ok(())
    }
}

/// `PATCH /v1/workers/{id}` response: the stored values after the update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerUpdateResponse {
    pub worker_id: WorkerId,
    pub permission_tier: PermissionTier,
    pub name: Option<String>,
    pub draining: bool,
}

/// `worker.updated` event payload: the Worker and which fields changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerUpdatedPayload {
    pub worker_id: WorkerId,
    /// Present field names, e.g. `permissionTier`, `name`.
    pub changed_fields: Vec<String>,
}

/// The Hub-wide Security & Trust policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecurityTrustSettings {
    /// A successful Pair leaves the Worker `pending` until an Admin approves it.
    pub require_worker_approval: bool,
}

impl Default for SecurityTrustSettings {
    fn default() -> Self {
        Self {
            require_worker_approval: true,
        }
    }
}

/// `PATCH /v1/settings/security-trust` request; an omitted field retains its value.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateSecurityTrustRequest {
    #[serde(default)]
    pub require_worker_approval: Option<bool>,
}

impl UpdateSecurityTrustRequest {
    /// Merge the supplied field over the stored policy.
    pub fn merged_over(self, current: SecurityTrustSettings) -> SecurityTrustSettings {
        SecurityTrustSettings {
            require_worker_approval: self
                .require_worker_approval
                .unwrap_or(current.require_worker_approval),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WorkerAttributeError {
    #[error("worker name must be non-empty and at most 64 characters")]
    InvalidName,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn policy_defaults_on_and_merges_omitted_fields() {
        let current = SecurityTrustSettings::default();
        assert!(current.require_worker_approval);
        let request: UpdateSecurityTrustRequest =
            serde_json::from_str(r#"{"requireWorkerApproval":false}"#).unwrap();
        assert!(!request.merged_over(current).require_worker_approval);
        assert!(
            serde_json::from_str::<UpdateSecurityTrustRequest>(r#"{"unknownField":false}"#)
                .is_err()
        );
    }

    #[test]
    fn approval_status_uses_snake_case_tokens() {
        assert_eq!(
            serde_json::to_value(WorkerApprovalStatus::Pending).unwrap(),
            "pending"
        );
        assert_eq!(
            serde_json::to_value(WorkerApprovalStatus::Revoked).unwrap(),
            "revoked"
        );
    }

    #[test]
    fn worker_update_request_is_optional_and_validated() {
        let empty: WorkerUpdateRequest = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, WorkerUpdateRequest::default());
        assert_eq!(empty.validate(), Ok(()));
        let request: WorkerUpdateRequest =
            serde_json::from_str(r#"{"permissionTier":"owner","name":"builder","draining":true}"#)
                .unwrap();
        assert_eq!(request.permission_tier, Some(PermissionTier::Owner));
        assert_eq!(request.draining, Some(true));
        assert_eq!(request.validate(), Ok(()));
        assert!(
            serde_json::from_str::<WorkerUpdateRequest>(r#"{"permissionTier":"admin"}"#).is_err()
        );
        assert!(serde_json::from_str::<WorkerUpdateRequest>(r#"{"slots":1}"#).is_err());
        let blank_name = WorkerUpdateRequest {
            name: Some("  ".into()),
            ..WorkerUpdateRequest::default()
        };
        assert_eq!(
            blank_name.validate(),
            Err(WorkerAttributeError::InvalidName)
        );
        let long_name = WorkerUpdateRequest {
            name: Some("n".repeat(MAX_WORKER_NAME_CHARS + 1)),
            ..WorkerUpdateRequest::default()
        };
        assert_eq!(long_name.validate(), Err(WorkerAttributeError::InvalidName));
        assert!(serde_json::from_str::<WorkerUpdateRequest>(r#"{"roles":["gpu"]}"#).is_err());
    }

    #[test]
    fn update_response_and_event_use_the_camel_case_shape() {
        let response = WorkerUpdateResponse {
            worker_id: WorkerId::new("0000000000000000").unwrap(),
            permission_tier: PermissionTier::Owner,
            name: Some("builder".into()),
            draining: true,
        };
        let value = serde_json::to_value(&response).unwrap();
        assert_eq!(value["permissionTier"], "owner");
        assert_eq!(value["name"], "builder");
        assert_eq!(value["draining"], true);
        let event = WorkerUpdatedPayload {
            worker_id: WorkerId::new("0000000000000000").unwrap(),
            changed_fields: vec!["name".into()],
        };
        assert_eq!(
            serde_json::to_value(&event).unwrap()["changedFields"],
            json!(["name"])
        );
    }
}
