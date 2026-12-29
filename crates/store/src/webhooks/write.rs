//! SQLite write path for dynamic webhooks: transactional create, partial update,
//! and delete.

use std::collections::BTreeMap;

use protocol::{SpaceId, TaskId, WorkerId, MAX_WEBHOOKS};
use rusqlite::{params, Connection, OptionalExtension};

use super::records::{load_meta, load_secret_pair};
use super::rules::{apply_filter_update, apply_headers_patch};
use super::sealed::{open_optional, parse_headers_bytes, seal_headers, seal_secret};
use super::types::{HeadersUpdate, NewWebhook, SecretUpdate, StoredWebhook, WebhookUpdate};
use crate::error::StoreError;
use crate::mcp_events_crypto::EventSecretKeyring;

/// Create one dynamic webhook. Duplicate ids are `StoreError::WebhookExists`; a full table is
/// `StoreError::WebhookLimitExceeded`.
pub(crate) fn create_webhook(
    conn: &mut Connection,
    input: &NewWebhook,
    keyring: &EventSecretKeyring,
    now_ms: i64,
) -> Result<StoredWebhook, StoreError> {
    protocol::validate_webhook_headers(&input.headers).map_err(StoreError::invalid)?;
    let tx = conn.transaction()?;
    let exists: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM webhooks WHERE id = ?1",
            params![input.id],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_some() {
        return Err(StoreError::WebhookExists);
    }
    let count: i64 = tx.query_row("SELECT COUNT(*) FROM webhooks", [], |row| row.get(0))?;
    if count >= i64::try_from(MAX_WEBHOOKS).unwrap_or(i64::MAX) {
        return Err(StoreError::WebhookLimitExceeded);
    }
    let (secret_nonce, secret_ciphertext) = seal_secret(
        keyring,
        input.secret.as_deref(),
        &input.id,
        EventSecretKeyring::seal_webhook_secret,
    )?;
    let (bearer_nonce, bearer_ciphertext) = seal_secret(
        keyring,
        input.bearer_token.as_deref(),
        &input.id,
        EventSecretKeyring::seal_webhook_bearer,
    )?;
    let (headers_nonce, headers_ciphertext) = seal_headers(keyring, &input.headers, &input.id)?;
    tx.execute(
        "INSERT INTO webhooks \
         (id, url, events_json, space_id, task_id, worker_id, enabled, \
          secret_nonce, secret_ciphertext, bearer_nonce, bearer_ciphertext, \
          headers_nonce, headers_ciphertext, created_at_ms, updated_at_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14)",
        params![
            input.id,
            input.url,
            serde_json::to_string(&input.events)?,
            input.filter.space_id.as_ref().map(SpaceId::as_str),
            input.filter.task_id.as_ref().map(TaskId::as_str),
            input.filter.worker_id.as_ref().map(WorkerId::as_str),
            i64::from(input.enabled),
            secret_nonce,
            secret_ciphertext,
            bearer_nonce,
            bearer_ciphertext,
            headers_nonce,
            headers_ciphertext,
            now_ms,
        ],
    )?;
    let stored = load_meta(&tx, keyring, &input.id)?
        .ok_or_else(|| StoreError::internal("webhook missing after insert"))?;
    tx.commit()?;
    Ok(stored)
}

/// Update one dynamic webhook in place.
pub(crate) fn update_webhook(
    conn: &mut Connection,
    id: &str,
    update: &WebhookUpdate,
    keyring: &EventSecretKeyring,
    now_ms: i64,
) -> Result<StoredWebhook, StoreError> {
    if update.is_empty() {
        return Err(StoreError::invalid(
            "webhook update must change at least one field",
        ));
    }
    let tx = conn.transaction()?;
    let current = load_meta(&tx, keyring, id)?.ok_or(StoreError::NotFound)?;
    let Some((sn, sc, bn, bc, hn, hc)) = load_secret_pair(&tx, id)? else {
        return Err(StoreError::NotFound);
    };
    let url = update.url.as_ref().unwrap_or(&current.url);
    let events = update.events.as_ref().unwrap_or(&current.events);
    let filter = apply_filter_update(&current.filter, &update.filter)?;
    let enabled = update.enabled.unwrap_or(current.enabled);
    let (secret_nonce, secret_ciphertext) = match &update.secret {
        SecretUpdate::Keep => (sn, sc),
        SecretUpdate::Clear => (None, None),
        SecretUpdate::Set(bytes) => {
            let (nonce, ciphertext) = EventSecretKeyring::seal_webhook_secret(keyring, bytes, id)?;
            (Some(nonce), Some(ciphertext))
        }
    };
    let (bearer_nonce, bearer_ciphertext) = match &update.bearer_token {
        SecretUpdate::Keep => (bn, bc),
        SecretUpdate::Clear => (None, None),
        SecretUpdate::Set(bytes) => {
            let (nonce, ciphertext) = EventSecretKeyring::seal_webhook_bearer(keyring, bytes, id)?;
            (Some(nonce), Some(ciphertext))
        }
    };
    let (headers_nonce, headers_ciphertext) = match &update.headers {
        HeadersUpdate::Keep => (hn, hc),
        HeadersUpdate::Clear => (None, None),
        HeadersUpdate::Replace(headers) => seal_headers(keyring, headers, id)?,
        HeadersUpdate::Patch { set, clear } => {
            let current_headers = match open_optional(
                keyring,
                hn,
                hc,
                EventSecretKeyring::open_webhook_headers,
                id,
                false,
            )? {
                Some(bytes) => parse_headers_bytes(&bytes)?,
                None => BTreeMap::new(),
            };
            let headers = apply_headers_patch(&current_headers, set, clear)?;
            seal_headers(keyring, &headers, id)?
        }
    };
    tx.execute(
        "UPDATE webhooks SET url = ?1, events_json = ?2, space_id = ?3, task_id = ?4, \
         worker_id = ?5, enabled = ?6, secret_nonce = ?7, secret_ciphertext = ?8, \
         bearer_nonce = ?9, bearer_ciphertext = ?10, headers_nonce = ?11, \
         headers_ciphertext = ?12, updated_at_ms = ?13 WHERE id = ?14",
        params![
            url,
            serde_json::to_string(events)?,
            filter.space_id.as_ref().map(SpaceId::as_str),
            filter.task_id.as_ref().map(TaskId::as_str),
            filter.worker_id.as_ref().map(WorkerId::as_str),
            i64::from(enabled),
            secret_nonce,
            secret_ciphertext,
            bearer_nonce,
            bearer_ciphertext,
            headers_nonce,
            headers_ciphertext,
            now_ms,
            id,
        ],
    )?;
    let stored = load_meta(&tx, keyring, id)?.ok_or(StoreError::NotFound)?;
    tx.commit()?;
    Ok(stored)
}

/// Delete one dynamic webhook.
pub(crate) fn delete_webhook(conn: &Connection, id: &str) -> Result<(), StoreError> {
    let removed = conn.execute("DELETE FROM webhooks WHERE id = ?1", params![id])?;
    if removed == 0 {
        return Err(StoreError::NotFound);
    }
    Ok(())
}
