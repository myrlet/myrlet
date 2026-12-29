//! Persistent messages for the shared operator Inbox.
use protocol::{
    AnswerMessageRequest, CreateMessageRequest, InboxMessage, InboxPage, InboxSummaryPage, SpaceId,
    UpdateMessageRequest,
};

use crate::ops::{invalid_id, message_page_path, query_path, Client};
use crate::ClientError;

fn message_path(id: &str) -> Result<String, ClientError> {
    if !protocol::is_message_id(id) {
        return Err(invalid_id());
    }
    Ok(format!("/v1/inbox/{id}"))
}

impl Client {
    pub async fn list_messages(
        &self,
        limit: Option<u8>,
        cursor: Option<&str>,
    ) -> Result<InboxPage, ClientError> {
        let path = message_page_path(String::from("/v1/inbox"), limit, "cursor", cursor);
        self.get_json(&path).await
    }

    /// Bounded per-Task pending-decision and unread-notice summary (`GET /v1/inbox/summary`).
    pub async fn list_inbox_summary(
        &self,
        limit: Option<u8>,
        cursor: Option<&str>,
    ) -> Result<InboxSummaryPage, ClientError> {
        let path = message_page_path(String::from("/v1/inbox/summary"), limit, "cursor", cursor);
        self.get_json(&path).await
    }

    /// Space-filtered per-Task pending-decision and unread-notice summary
    /// (`GET /v1/inbox/summary?spaceId=...`).
    pub async fn list_inbox_summary_for_space(
        &self,
        space_id: &SpaceId,
        limit: Option<u8>,
        cursor: Option<&str>,
    ) -> Result<InboxSummaryPage, ClientError> {
        if !space_id.is_canonical() {
            return Err(invalid_id());
        }
        let path = query_path("/v1/inbox/summary".to_owned(), |query| {
            query.append_pair("spaceId", space_id.as_str());
            if let Some(limit) = limit {
                query.append_pair("limit", &limit.to_string());
            }
            if let Some(cursor) = cursor {
                query.append_pair("cursor", cursor);
            }
        });
        self.get_json(&path).await
    }

    pub async fn get_message(&self, id: &str) -> Result<InboxMessage, ClientError> {
        self.get_json(&message_path(id)?).await
    }

    pub async fn create_message(
        &self,
        key: &str,
        request: &CreateMessageRequest,
    ) -> Result<InboxMessage, ClientError> {
        self.write_json(reqwest::Method::POST, "/v1/inbox", Some(key), request)
            .await
    }

    pub async fn update_message(
        &self,
        key: &str,
        id: &str,
        request: &UpdateMessageRequest,
    ) -> Result<InboxMessage, ClientError> {
        self.write_json(
            reqwest::Method::PATCH,
            &message_path(id)?,
            Some(key),
            request,
        )
        .await
    }

    /// Record one answer to a decision request and forward it to the originating Task.
    pub async fn answer_message(
        &self,
        key: &str,
        id: &str,
        request: &AnswerMessageRequest,
    ) -> Result<InboxMessage, ClientError> {
        let path = format!("{}/answer", message_path(id)?);
        self.write_json(reqwest::Method::POST, &path, Some(key), request)
            .await
    }
}
