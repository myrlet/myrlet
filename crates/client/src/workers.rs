//! Worker enrollment and fleet administration over any [`Transport`].

use myrlet_protocol::{
    CreateEnrollmentCodeRequest, CreateEnrollmentCodeResponse, SecurityTrustSettings,
    UpdateSecurityTrustRequest, WorkerCredentials, WorkerDetailView, WorkerId, WorkerListResponse,
    WorkerUpdateRequest, WorkerUpdateResponse,
};

use crate::error::ClientError;
use crate::ops::{decode_direct, invalid_segment, Client};
use crate::transport::Transport;
use crate::wire::encode_json;

impl<T: Transport> Client<T> {
    /// Issue a one-time Worker pairing code (`POST /v1/enrollment-codes`).
    pub async fn create_enrollment_code(
        &self,
        req: &CreateEnrollmentCodeRequest,
    ) -> Result<CreateEnrollmentCodeResponse, ClientError> {
        let body = self
            .post("/v1/enrollment-codes", None, encode_json(req)?)
            .await?;
        decode_direct(&body)
    }

    /// List enrolled Workers with connectivity and inventory (`GET /v1/workers`).
    pub async fn list_workers(&self) -> Result<WorkerListResponse, ClientError> {
        decode_direct(&self.get("/v1/workers").await?)
    }

    /// Read one Worker's detail, inventory, and claimable Task IDs (`GET /v1/workers/{id}`).
    pub async fn get_worker(&self, id: &WorkerId) -> Result<WorkerDetailView, ClientError> {
        if !id.is_valid_segment() {
            return Err(invalid_segment());
        }
        decode_direct(&self.get(&format!("/v1/workers/{id}")).await?)
    }

    /// Update any present Worker attribute (`PATCH /v1/workers/{id}`).
    pub async fn update_worker(
        &self,
        id: &WorkerId,
        req: &WorkerUpdateRequest,
    ) -> Result<WorkerUpdateResponse, ClientError> {
        if !id.is_valid_segment() {
            return Err(invalid_segment());
        }
        let body = self
            .exchange(
                "PATCH",
                &format!("/v1/workers/{id}"),
                true,
                None,
                Some(encode_json(req)?),
            )
            .await?;
        decode_direct(&body)
    }

    /// Rotate a Worker credential, fencing its WSS session (`POST /v1/workers/{id}/rotate`).
    pub async fn rotate_worker(&self, id: &WorkerId) -> Result<WorkerCredentials, ClientError> {
        if !id.is_valid_segment() {
            return Err(invalid_segment());
        }
        let body = self
            .exchange(
                "POST",
                &format!("/v1/workers/{id}/rotate"),
                true,
                None,
                None,
            )
            .await?;
        decode_direct(&body)
    }

    /// Revoke a Worker credential and disconnect it (`POST /v1/workers/{id}/revoke`).
    pub async fn revoke_worker(&self, id: &WorkerId) -> Result<(), ClientError> {
        if !id.is_valid_segment() {
            return Err(invalid_segment());
        }
        self.exchange(
            "POST",
            &format!("/v1/workers/{id}/revoke"),
            true,
            None,
            None,
        )
        .await
        .map(|_| ())
    }

    /// Approve a pending Worker (`POST /v1/workers/{id}/approve`).
    pub async fn approve_worker(&self, id: &WorkerId) -> Result<(), ClientError> {
        if !id.is_valid_segment() {
            return Err(invalid_segment());
        }
        self.exchange(
            "POST",
            &format!("/v1/workers/{id}/approve"),
            true,
            None,
            None,
        )
        .await
        .map(|_| ())
    }

    /// Read the Hub-wide Security & Trust policy (`GET /v1/settings/security-trust`).
    pub async fn security_trust(&self) -> Result<SecurityTrustSettings, ClientError> {
        decode_direct(&self.get("/v1/settings/security-trust").await?)
    }

    /// Update the policy and return the stored value (`PATCH /v1/settings/security-trust`).
    pub async fn update_security_trust(
        &self,
        request: &UpdateSecurityTrustRequest,
    ) -> Result<SecurityTrustSettings, ClientError> {
        let body = self
            .exchange(
                "PATCH",
                "/v1/settings/security-trust",
                true,
                None,
                Some(encode_json(request)?),
            )
            .await?;
        decode_direct(&body)
    }
}
