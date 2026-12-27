use super::{decode_direct, Client};
use crate::error::ClientError;
use crate::wire::encode_json;

impl Client {
    /// List standalone Schedules (`GET /v1/schedules`).
    pub async fn list_schedules(&self) -> Result<protocol::ScheduleListResponse, ClientError> {
        decode_direct(&self.get("/v1/schedules").await?)
    }

    /// Read one Schedule (`GET /v1/schedules/{id}`).
    pub async fn get_schedule(
        &self,
        id: &protocol::ScheduleId,
    ) -> Result<protocol::Schedule, ClientError> {
        decode_direct(&self.get(&format!("/v1/schedules/{id}")).await?)
    }

    /// Create one Schedule (`POST /v1/schedules`).
    pub async fn create_schedule(
        &self,
        idempotency_key: &str,
        request: &protocol::CreateScheduleRequest,
    ) -> Result<protocol::Schedule, ClientError> {
        decode_direct(
            &self
                .post("/v1/schedules", Some(idempotency_key), encode_json(request))
                .await?,
        )
    }

    /// Edit one Schedule (`PATCH /v1/schedules/{id}`).
    pub async fn update_schedule(
        &self,
        idempotency_key: &str,
        id: &protocol::ScheduleId,
        request: &protocol::UpdateScheduleRequest,
    ) -> Result<protocol::Schedule, ClientError> {
        self.write_json(
            reqwest::Method::PATCH,
            &format!("/v1/schedules/{id}"),
            Some(idempotency_key),
            request,
        )
        .await
    }

    /// Delete one Schedule (`DELETE /v1/schedules/{id}`).
    pub async fn delete_schedule(
        &self,
        idempotency_key: &str,
        id: &protocol::ScheduleId,
    ) -> Result<protocol::DeleteScheduleResponse, ClientError> {
        self.delete_json(&format!("/v1/schedules/{id}"), Some(idempotency_key))
            .await
    }
}
