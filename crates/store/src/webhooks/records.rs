//! SQLite read path for dynamic webhooks: metadata decoding and secret-material
//! loading, without write transactions.

use std::collections::BTreeMap;

use protocol::{EventFilter, EventName, SpaceId, TaskId, WorkerId};
use rusqlite::{params, Connection, OptionalExtension};

use super::sealed::{open_optional, parse_headers_bytes, SecretRow};
use super::types::{StoredWebhook, StoredWebhookWithSecrets};
use crate::error::StoreError;
use crate::mcp_events_crypto::EventSecretKeyring;

const META_COLUMNS: &str = "id, url, events_json, space_id, task_id, worker_id, enabled, \
     secret_nonce IS NOT NULL, bearer_nonce IS NOT NULL, headers_nonce IS NOT NULL, \
     headers_nonce, headers_ciphertext, created_at_ms, updated_at_ms";

type RawMeta = (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    i64,
    i64,
    i64,
    i64,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    i64,
    i64,
);

fn decode_meta(
    raw: RawMeta,
    keyring: &EventSecretKeyring,
    tolerate_unseal_failure: bool,
) -> Result<StoredWebhook, StoreError> {
    let (
        id,
        url,
        events_json,
        space_id,
        task_id,
        worker_id,
        enabled,
        has_secret,
        has_bearer_token,
        has_headers,
        headers_nonce,
        headers_ciphertext,
        created_at_ms,
        updated_at_ms,
    ) = raw;
    let events: Vec<EventName> = serde_json::from_str(&events_json)
        .map_err(|_| StoreError::corrupt("stored webhook events are invalid JSON"))?;
    let space_id = match space_id {
        None => None,
        Some(raw) => {
            let id = SpaceId::new(raw);
            if !id.is_canonical() {
                return Err(StoreError::corrupt(
                    "stored webhook space_id is not a canonical Space id",
                ));
            }
            Some(id)
        }
    };
    let task_id = task_id
        .map(|raw| {
            TaskId::new(raw).map_err(|_| StoreError::corrupt("stored webhook task_id is invalid"))
        })
        .transpose()?;
    let worker_id = worker_id
        .map(|raw| {
            WorkerId::new(raw)
                .map_err(|_| StoreError::corrupt("stored webhook worker_id is invalid"))
        })
        .transpose()?;
    let headers = open_optional(
        keyring,
        headers_nonce,
        headers_ciphertext,
        EventSecretKeyring::open_webhook_headers,
        &id,
        tolerate_unseal_failure,
    )?;
    let header_names = match headers {
        Some(bytes) => parse_headers_bytes(&bytes)?.into_keys().collect(),
        None => Vec::new(),
    };
    Ok(StoredWebhook {
        id,
        url,
        events,
        filter: EventFilter {
            space_id,
            task_id,
            worker_id,
        },
        enabled: enabled != 0,
        has_secret: has_secret != 0,
        has_bearer_token: has_bearer_token != 0,
        has_headers: has_headers != 0,
        header_names,
        created_at_ms,
        updated_at_ms,
    })
}

fn read_meta(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawMeta> {
    row.try_into()
}

pub(super) fn load_meta(
    conn: &Connection,
    keyring: &EventSecretKeyring,
    id: &str,
) -> Result<Option<StoredWebhook>, StoreError> {
    let raw: Option<RawMeta> = conn
        .query_row(
            &format!("SELECT {META_COLUMNS} FROM webhooks WHERE id = ?1"),
            params![id],
            read_meta,
        )
        .optional()?;
    raw.map(|raw| decode_meta(raw, keyring, true)).transpose()
}

pub(super) fn load_secret_pair(
    conn: &Connection,
    id: &str,
) -> Result<Option<SecretRow>, StoreError> {
    let row: Option<SecretRow> = conn
        .query_row(
            "SELECT secret_nonce, secret_ciphertext, bearer_nonce, bearer_ciphertext, \
             headers_nonce, headers_ciphertext FROM webhooks WHERE id = ?1",
            params![id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .optional()?;
    if let Some((sn, sc, bn, bc, hn, hc)) = &row {
        if sn.is_some() != sc.is_some()
            || bn.is_some() != bc.is_some()
            || hn.is_some() != hc.is_some()
        {
            return Err(StoreError::corrupt(
                "stored webhook secret material is incomplete",
            ));
        }
    }
    Ok(row)
}

fn read_with_secrets(
    conn: &Connection,
    keyring: &EventSecretKeyring,
    id: &str,
    tolerate_unseal_failure: bool,
) -> Result<Option<StoredWebhookWithSecrets>, StoreError> {
    let Some(webhook) = load_meta(conn, keyring, id)? else {
        return Ok(None);
    };
    let Some((sn, sc, bn, bc, hn, hc)) = load_secret_pair(conn, id)? else {
        return Err(StoreError::corrupt("stored webhook is missing its row"));
    };
    let secret = open_optional(
        keyring,
        sn,
        sc,
        EventSecretKeyring::open_webhook_secret,
        id,
        tolerate_unseal_failure,
    )?;
    let bearer_token = open_optional(
        keyring,
        bn,
        bc,
        EventSecretKeyring::open_webhook_bearer,
        id,
        tolerate_unseal_failure,
    )?;
    let headers_bytes = open_optional(
        keyring,
        hn,
        hc,
        EventSecretKeyring::open_webhook_headers,
        id,
        tolerate_unseal_failure,
    )?;
    let headers = match headers_bytes {
        None => BTreeMap::new(),
        Some(bytes) => parse_headers_bytes(&bytes)?
            .into_iter()
            .map(|(name, value)| (name, value.into_bytes()))
            .collect(),
    };
    Ok(Some(StoredWebhookWithSecrets {
        webhook,
        secret,
        bearer_token,
        headers,
    }))
}

/// List every dynamic webhook in id order, without secret material.
pub(crate) fn list_webhooks(
    conn: &Connection,
    keyring: &EventSecretKeyring,
) -> Result<Vec<StoredWebhook>, StoreError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {META_COLUMNS} FROM webhooks ORDER BY id ASC"
    ))?;
    let rows = stmt.query_map([], read_meta)?;
    let mut webhooks = Vec::new();
    for row in rows {
        webhooks.push(decode_meta(row?, keyring, true)?);
    }
    Ok(webhooks)
}

/// Load one dynamic webhook without secret material.
pub(crate) fn get_webhook(
    conn: &Connection,
    keyring: &EventSecretKeyring,
    id: &str,
) -> Result<Option<StoredWebhook>, StoreError> {
    load_meta(conn, keyring, id)
}

/// List every dynamic webhook with opened secret material for fan-out.
pub(crate) fn list_webhooks_with_secrets(
    conn: &Connection,
    keyring: &EventSecretKeyring,
) -> Result<Vec<StoredWebhookWithSecrets>, StoreError> {
    let ids = list_webhooks(conn, keyring)?
        .into_iter()
        .map(|webhook| webhook.id)
        .collect::<Vec<_>>();
    let mut loaded = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(item) = read_with_secrets(conn, keyring, &id, true)? {
            loaded.push(item);
        }
    }
    Ok(loaded)
}

/// Load one dynamic webhook with opened secret material for an explicit test.
pub(crate) fn get_webhook_with_secrets(
    conn: &Connection,
    id: &str,
    keyring: &EventSecretKeyring,
) -> Result<Option<StoredWebhookWithSecrets>, StoreError> {
    read_with_secrets(conn, keyring, id, false)
}
