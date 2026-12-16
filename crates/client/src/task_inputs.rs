//! Durable Task input reads and explicit exceptional-batch resolution.

use protocol::{
    is_task_input_batch_id, ResolveTaskInputBatchRequest, ResolveTaskInputBatchResponse, TaskId,
    TaskInputListResponse, TaskInputResolution, TaskInputStatus,
};

use crate::error::ClientError;
use crate::ops::{decode_direct, invalid_id, Client};
use crate::wire::encode_json;

impl Client {
    /// List one Task's durable inputs (`GET /v1/tasks/{id}/inputs`).
    pub async fn list_task_inputs(
        &self,
        id: &TaskId,
        status: Option<TaskInputStatus>,
    ) -> Result<TaskInputListResponse, ClientError> {
        if !id.is_canonical() {
            return Err(invalid_id());
        }
        let path = match status {
            Some(status) => format!("/v1/tasks/{id}/inputs?status={}", status.as_str()),
            None => format!("/v1/tasks/{id}/inputs"),
        };
        decode_direct(&self.get(&path).await?)
    }

    /// Explicitly resolve one uncertain batch (`POST .../inputs/batches/{batchId}/resolve`).
    pub async fn resolve_task_input_batch(
        &self,
        id: &TaskId,
        batch_id: &str,
        resolution: TaskInputResolution,
    ) -> Result<ResolveTaskInputBatchResponse, ClientError> {
        if !id.is_canonical() || !is_task_input_batch_id(batch_id) {
            return Err(invalid_id());
        }
        let path = format!("/v1/tasks/{id}/inputs/batches/{batch_id}/resolve");
        let request = ResolveTaskInputBatchRequest { resolution };
        decode_direct(&self.post(&path, None, encode_json(&request)).await?)
    }
}
