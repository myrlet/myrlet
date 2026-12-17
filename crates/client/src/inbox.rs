//! Persistent messages for the shared operator Inbox.
use protocol::{
    AnswerMessageRequest, CreateMessageRequest, InboxMessage, InboxPage, InboxSummaryPage,
    UpdateMessageRequest,
};

use crate::ops::{decode_direct, invalid_id, Client};
use crate::wire::encode_json;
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
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        if let Some(limit) = limit {
            query.append_pair("limit", &limit.to_string());
        }
        if let Some(cursor) = cursor {
            query.append_pair("cursor", cursor);
        }
        let query = query.finish();
        let mut path = String::from("/v1/inbox");
        if !query.is_empty() {
            path.push('?');
            path.push_str(&query);
        }
        decode_direct(&self.get(&path).await?)
    }

    /// Bounded per-Task pending-decision and unread-notice summary (`GET /v1/inbox/summary`).
    pub async fn list_inbox_summary(
        &self,
        limit: Option<u8>,
        cursor: Option<&str>,
    ) -> Result<InboxSummaryPage, ClientError> {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        if let Some(limit) = limit {
            query.append_pair("limit", &limit.to_string());
        }
        if let Some(cursor) = cursor {
            query.append_pair("cursor", cursor);
        }
        let query = query.finish();
        let mut path = String::from("/v1/inbox/summary");
        if !query.is_empty() {
            path.push('?');
            path.push_str(&query);
        }
        decode_direct(&self.get(&path).await?)
    }

    pub async fn get_message(&self, id: &str) -> Result<InboxMessage, ClientError> {
        decode_direct(&self.get(&message_path(id)?).await?)
    }

    pub async fn create_message(
        &self,
        key: &str,
        request: &CreateMessageRequest,
    ) -> Result<InboxMessage, ClientError> {
        decode_direct(
            &self
                .post("/v1/inbox", Some(key), encode_json(request))
                .await?,
        )
    }

    pub async fn update_message(
        &self,
        key: &str,
        id: &str,
        request: &UpdateMessageRequest,
    ) -> Result<InboxMessage, ClientError> {
        decode_direct(
            &self
                .exchange(
                    reqwest::Method::PATCH,
                    &message_path(id)?,
                    true,
                    Some(key),
                    Some(encode_json(request)),
                )
                .await?,
        )
    }

    /// Record one answer to a decision request and forward it to the originating Task.
    pub async fn answer_message(
        &self,
        key: &str,
        id: &str,
        request: &AnswerMessageRequest,
    ) -> Result<InboxMessage, ClientError> {
        let path = format!("{}/answer", message_path(id)?);
        decode_direct(&self.post(&path, Some(key), encode_json(request)).await?)
    }
}
