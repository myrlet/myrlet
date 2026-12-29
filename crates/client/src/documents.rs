//! Coordinator-only Document API over the native client (`GET|PUT /v1/documents`).
//!
//! Document IDs are validated with the protocol rule before they enter a URL path segment.

use protocol::{
    Document, DocumentMetadata, DocumentRevision, DocumentRevisionListResponse, DocumentSlot,
    PutDocumentRequest, DOCUMENT_ID_RULE,
};

use crate::error::ClientError;
use crate::ops::Client;

/// Reject a malformed Document ID before it can reach a URL.
fn document_segment(id: &str) -> Result<String, ClientError> {
    DocumentSlot::parse(id)
        .map(|slot| slot.id())
        .ok_or_else(|| ClientError::InvalidArgument(DOCUMENT_ID_RULE.to_string()))
}

impl Client {
    /// One coordinator Document (`GET /v1/documents/{id}`).
    pub async fn get_document(&self, id: &str) -> Result<Document, ClientError> {
        let id = document_segment(id)?;
        self.get_json(&format!("/v1/documents/{id}")).await
    }

    /// One coordinator Document's revision metadata without its Markdown body
    /// (`GET /v1/documents/{id}?metadataOnly=true`).
    pub async fn get_document_metadata(&self, id: &str) -> Result<DocumentMetadata, ClientError> {
        let id = document_segment(id)?;
        self.get_json(&format!("/v1/documents/{id}?metadataOnly=true"))
            .await
    }

    /// Write one coordinator Document under optimistic locking (`PUT /v1/documents/{id}`).
    pub async fn put_document(
        &self,
        id: &str,
        request: &PutDocumentRequest,
    ) -> Result<Document, ClientError> {
        let id = document_segment(id)?;
        let path = format!("/v1/documents/{id}");
        self.write_json(reqwest::Method::PUT, &path, None, request)
            .await
    }

    /// Retained prior revisions for one Document, newest first
    /// (`GET /v1/documents/{id}/revisions`).
    pub async fn list_document_revisions(
        &self,
        id: &str,
    ) -> Result<DocumentRevisionListResponse, ClientError> {
        let id = document_segment(id)?;
        self.get_json(&format!("/v1/documents/{id}/revisions"))
            .await
    }

    /// One retained prior revision (`GET /v1/documents/{id}/revisions?revision=N`).
    pub async fn get_document_revision(
        &self,
        id: &str,
        revision: u64,
    ) -> Result<DocumentRevision, ClientError> {
        let id = document_segment(id)?;
        let page: DocumentRevisionListResponse = self
            .get_json(&format!("/v1/documents/{id}/revisions?revision={revision}"))
            .await?;
        page.revisions.into_iter().next().ok_or_else(|| {
            ClientError::Decode("the Hub returned no matching Document revision".into())
        })
    }
}
