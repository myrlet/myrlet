//! Durable dynamic outbound webhooks (`webhooks.md`): metadata in SQLite and
//! secret/bearer/header material sealed with the Hub-local AES-256-GCM master key.
//! Delivery stays in memory.

use std::collections::BTreeMap;
use std::fmt;

use protocol::{EventFilter, EventName, SpaceId, TaskId, WorkerId};
use rusqlite::{params, Connection, OptionalExtension};

use crate::error::StoreError;
use crate::mcp_events_crypto::EventSecretKeyring;

/// Sanitized stored webhook metadata without secret, bearer, or header value material.
#[derive(Debug, Clone)]
pub struct StoredWebhook {
    pub id: String,
    pub url: String,
    pub events: Vec<EventName>,
    pub filter: EventFilter,
    pub enabled: bool,
    pub has_secret: bool,
    pub has_bearer_token: bool,
    pub has_headers: bool,
    pub header_names: Vec<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Stored webhook plus opened material for Hub delivery or an explicit test.
#[derive(Clone)]
pub struct StoredWebhookWithSecrets {
    pub webhook: StoredWebhook,
    pub secret: Option<Vec<u8>>,
    pub bearer_token: Option<Vec<u8>>,
    pub headers: BTreeMap<String, Vec<u8>>,
}

impl fmt::Debug for StoredWebhookWithSecrets {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoredWebhookWithSecrets")
            .field("webhook", &self.webhook)
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .field(
                "bearer_token",
                &self.bearer_token.as_ref().map(|_| "<redacted>"),
            )
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// Input for creating one validated dynamic webhook.
pub struct NewWebhook {
    pub id: String,
    pub url: String,
    pub events: Vec<EventName>,
    pub filter: EventFilter,
    pub enabled: bool,
    pub secret: Option<Vec<u8>>,
    pub bearer_token: Option<Vec<u8>>,
    pub headers: BTreeMap<String, String>,
}

/// One optional secret update: leave unchanged, clear, or replace.
#[derive(Default)]
pub enum SecretUpdate {
    #[default]
    Keep,
    Clear,
    Set(Vec<u8>),
}

/// Custom static header map update: leave unchanged, clear, replace, or apply incremental
/// set/clear operations for the CLI's single-header flags.
#[derive(Default)]
pub enum HeadersUpdate {
    #[default]
    Keep,
    Clear,
    Replace(BTreeMap<String, String>),
    Patch {
        set: BTreeMap<String, String>,
        clear: Vec<String>,
    },
}

/// Partial update for one dynamic webhook's optional scope filter.
///
/// `None` keeps the current field, `Some(None)` clears it, and `Some(Some(raw))` validates
/// and replaces it. Applying the patch inside the update transaction keeps concurrent
/// partial filter PATCHes from overwriting each other.
#[derive(Default)]
pub struct WebhookFilterUpdate {
    pub space_id: Option<Option<String>>,
    pub task_id: Option<Option<String>>,
    pub worker_id: Option<Option<String>>,
}

impl WebhookFilterUpdate {
    pub fn is_empty(&self) -> bool {
        self.space_id.is_none() && self.task_id.is_none() && self.worker_id.is_none()
    }
}

/// Validated partial update for one dynamic webhook.
#[derive(Default)]
pub struct WebhookUpdate {
    pub url: Option<String>,
    pub events: Option<Vec<EventName>>,
    pub filter: WebhookFilterUpdate,
    pub enabled: Option<bool>,
    pub secret: SecretUpdate,
    pub bearer_token: SecretUpdate,
    pub headers: HeadersUpdate,
}

impl WebhookUpdate {
    pub fn is_empty(&self) -> bool {
        self.url.is_none()
            && self.events.is_none()
            && self.filter.is_empty()
            && self.enabled.is_none()
            && matches!(self.secret, SecretUpdate::Keep)
            && matches!(self.bearer_token, SecretUpdate::Keep)
            && matches!(self.headers, HeadersUpdate::Keep)
    }
}

const META_COLUMNS: &str = "id, url, events_json, space_id, task_id, worker_id, enabled, \
     secret_nonce IS NOT NULL, bearer_nonce IS NOT NULL, headers_nonce IS NOT NULL, \
     headers_nonce, headers_ciphertext, created_at_ms, updated_at_ms";

type SealedSecret = (Vec<u8>, Vec<u8>);
type SecretBlobs = (Option<Vec<u8>>, Option<Vec<u8>>);
type SecretRow = (
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
);
type OpenSecretFn = fn(&EventSecretKeyring, &[u8], &[u8], &str) -> Result<Vec<u8>, StoreError>;
type SealSecretFn = fn(&EventSecretKeyring, &[u8], &str) -> Result<SealedSecret, StoreError>;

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

fn parse_headers_bytes(bytes: &[u8]) -> Result<BTreeMap<String, String>, StoreError> {
    serde_json::from_slice(bytes)
        .map_err(|_| StoreError::corrupt("stored webhook headers are invalid JSON"))
}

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

fn load_meta(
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

fn load_secret_pair(conn: &Connection, id: &str) -> Result<Option<SecretRow>, StoreError> {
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

fn open_optional(
    keyring: &EventSecretKeyring,
    nonce: Option<Vec<u8>>,
    ciphertext: Option<Vec<u8>>,
    open: OpenSecretFn,
    id: &str,
    tolerate_unseal_failure: bool,
) -> Result<Option<Vec<u8>>, StoreError> {
    match (nonce, ciphertext) {
        (None, None) => Ok(None),
        (Some(nonce), Some(ciphertext)) => match open(keyring, &nonce, &ciphertext, id) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(_) if tolerate_unseal_failure => Ok(None),
            Err(error) => Err(error),
        },
        _ => Err(StoreError::corrupt(
            "stored webhook secret material is incomplete",
        )),
    }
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

fn parse_space_filter(raw: Option<&str>) -> Result<Option<SpaceId>, StoreError> {
    match raw {
        None => Ok(None),
        Some(raw) => {
            let parsed = SpaceId::new(raw);
            if !parsed.is_canonical() {
                return Err(StoreError::invalid("spaceId is not a canonical Space id"));
            }
            Ok(Some(parsed))
        }
    }
}

fn parse_task_filter(raw: Option<&str>) -> Result<Option<TaskId>, StoreError> {
    match raw {
        None => Ok(None),
        Some(raw) => TaskId::new(raw)
            .map(Some)
            .map_err(|_| StoreError::invalid("taskId is not a canonical Task id")),
    }
}

fn parse_worker_filter(raw: Option<&str>) -> Result<Option<WorkerId>, StoreError> {
    match raw {
        None => Ok(None),
        Some(raw) => WorkerId::new(raw)
            .map(Some)
            .map_err(|_| StoreError::invalid("workerId is not a canonical Worker id")),
    }
}

fn apply_filter_update(
    current: &EventFilter,
    update: &WebhookFilterUpdate,
) -> Result<EventFilter, StoreError> {
    let space_id = match &update.space_id {
        None => current.space_id.clone(),
        Some(raw) => parse_space_filter(raw.as_deref())?,
    };
    let task_id = match &update.task_id {
        None => current.task_id.clone(),
        Some(raw) => parse_task_filter(raw.as_deref())?,
    };
    let worker_id = match &update.worker_id {
        None => current.worker_id.clone(),
        Some(raw) => parse_worker_filter(raw.as_deref())?,
    };
    Ok(EventFilter {
        space_id,
        task_id,
        worker_id,
    })
}

fn seal_secret(
    keyring: &EventSecretKeyring,
    value: Option<&[u8]>,
    id: &str,
    seal: SealSecretFn,
) -> Result<SecretBlobs, StoreError> {
    match value {
        None => Ok((None, None)),
        Some(bytes) => {
            seal(keyring, bytes, id).map(|(nonce, ciphertext)| (Some(nonce), Some(ciphertext)))
        }
    }
}

fn seal_headers(
    keyring: &EventSecretKeyring,
    headers: &BTreeMap<String, String>,
    id: &str,
) -> Result<SecretBlobs, StoreError> {
    protocol::validate_webhook_headers(headers).map_err(StoreError::invalid)?;
    if headers.is_empty() {
        return Ok((None, None));
    }
    let bytes = serde_json::to_vec(headers)?;
    seal_secret(
        keyring,
        Some(&bytes),
        id,
        EventSecretKeyring::seal_webhook_headers,
    )
}

fn apply_headers_patch(
    current: &BTreeMap<String, String>,
    set: &BTreeMap<String, String>,
    clear: &[String],
) -> Result<BTreeMap<String, String>, StoreError> {
    // Folding into the existing map would otherwise silently discard case-only duplicates.
    protocol::validate_webhook_headers(set).map_err(StoreError::invalid)?;
    for name in clear {
        if !protocol::is_webhook_header_name(name)
            || protocol::is_reserved_webhook_header_name(name)
        {
            return Err(StoreError::invalid(
                "headers contains an invalid header name",
            ));
        }
    }
    let mut next = current.clone();
    for name in clear {
        next.retain(|existing, _| !existing.eq_ignore_ascii_case(name));
    }
    for (name, value) in set {
        next.retain(|existing, _| !existing.eq_ignore_ascii_case(name));
        next.insert(name.clone(), value.clone());
    }
    protocol::validate_webhook_headers(&next).map_err(StoreError::invalid)?;
    Ok(next)
}

/// Create one dynamic webhook. Duplicate ids are `StoreError::WebhookExists`.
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

#[test]
fn a_header_patch_must_not_overwrite_case_only_duplicates_within_set() {
    let current = BTreeMap::from([("X-Key".into(), "old".into())]);
    let mut set = BTreeMap::from([("x-key".into(), "new".into())]);
    assert_eq!(apply_headers_patch(&current, &set, &[]).unwrap(), set);
    set.insert("X-Key".into(), "other".into());
    let error = apply_headers_patch(&current, &set, &[]).unwrap_err();
    assert!(error.to_string().contains("duplicate header name"));
}
