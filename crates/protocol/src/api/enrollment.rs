//! Enrollment and Worker pairing wire DTOs with redacted plaintext diagnostics.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::id::WorkerId;

/// `POST /v1/enrollment-codes` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateEnrollmentCodeRequest {
    pub ttl_seconds: Option<u64>,
    pub suggested_worker_id: Option<WorkerId>,
    #[serde(default)]
    pub auto_approve: bool,
}

/// `POST /v1/enrollment-codes` response.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateEnrollmentCodeResponse {
    pub enrollment_code: String,
    pub expires_at_ms: i64,
    pub suggested_worker_id: Option<WorkerId>,
    #[serde(default)]
    pub auto_approve: bool,
}

impl fmt::Debug for CreateEnrollmentCodeResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CreateEnrollmentCodeResponse")
            .field("enrollment_code", &"<redacted>")
            .field("expires_at_ms", &self.expires_at_ms)
            .field("suggested_worker_id", &self.suggested_worker_id)
            .field("auto_approve", &self.auto_approve)
            .finish()
    }
}

/// `POST /v1/worker/pair` request.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PairWorkerRequest {
    pub enrollment_code: String,
    pub worker_id: Option<WorkerId>,
}

impl fmt::Debug for PairWorkerRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairWorkerRequest")
            .field("enrollment_code", &"<redacted>")
            .field("worker_id", &self.worker_id)
            .finish()
    }
}
