//! Live Task append control (`POST /v1/tasks/{id}/control`).
//!
//! Answers `200 TaskControlReply`; an outcome other than `accepted` is an ordinary answer,
//! not a client error. `requestId` is the end-to-end correlation key, so repeating an
//! ambiguous request with the same ID is safe and no `Idempotency-Key` is sent.

use myrlet_protocol::{TaskControlReply, TaskControlRequest, TaskId};

use crate::error::ClientError;
use crate::ops::{decode_direct, invalid_segment, Client};
use crate::wire::encode_json;

impl Client {
    /// Relay one Append Message to the Task's live execution.
    pub async fn control_task(
        &self,
        id: &TaskId,
        request: &TaskControlRequest,
    ) -> Result<TaskControlReply, ClientError> {
        if !id.is_valid_segment() {
            return Err(invalid_segment());
        }
        let path = format!("/v1/tasks/{id}/control");
        decode_direct(&self.post(&path, None, encode_json(request)).await?)
    }
}
