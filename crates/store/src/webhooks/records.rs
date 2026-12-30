//! SQLite read path for dynamic webhooks: metadata decoding and secret-material
//! loading, without write transactions.

use std::collections::BTreeMap;

use protocol::{EventFilter, EventName, SpaceId, TaskId, WorkerId};
use rusqlite::{params, Connection, OptionalExtension};

use super::sealed::{open_optional, parse_headers_bytes, SecretRow};
use super::types::{StoredWebhook, StoredWebhookCandidate, StoredWebhookWithSecrets};
use crate::error::StoreError;
use crate::mcp_events_crypto::EventSecretKeyring;

const META_COLUMNS: &str = "id, url, events_json, space_id, task_id, worker_id, enabled, \
     secret_nonce IS NOT NULL, bearer_nonce IS NOT NULL, headers_nonce IS NOT NULL, \
     headers_nonce, headers_ciphertext, created_at_ms, updated_at_ms";
const CANDIDATE_COLUMNS: &str = "id, events_json, space_id, task_id, worker_id, enabled";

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

type RawWithSecrets = (
    RawMeta,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
);

type RawCandidate = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    i64,
);

fn decode_filter(
    events_json: &str,
    space_id: Option<String>,
    task_id: Option<String>,
    worker_id: Option<String>,
) -> Result<(Vec<EventName>, EventFilter), StoreError> {
    let events: Vec<EventName> = serde_json::from_str(events_json)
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
    Ok((
        events,
        EventFilter {
            space_id,
            task_id,
            worker_id,
        },
    ))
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
    let (events, filter) = decode_filter(&events_json, space_id, task_id, worker_id)?;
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
        filter,
        enabled: enabled != 0,
        has_secret: has_secret != 0,
        has_bearer_token: has_bearer_token != 0,
        has_headers: has_headers != 0,
        header_names,
        created_at_ms,
        updated_at_ms,
    })
}

fn decode_candidate(raw: RawCandidate) -> Result<StoredWebhookCandidate, StoreError> {
    let (id, events_json, space_id, task_id, worker_id, enabled) = raw;
    let (events, filter) = decode_filter(&events_json, space_id, task_id, worker_id)?;
    Ok(StoredWebhookCandidate {
        id,
        events,
        filter,
        enabled: enabled != 0,
    })
}

fn read_meta(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawMeta> {
    row.try_into()
}

fn read_candidate(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawCandidate> {
    row.try_into()
}

fn read_with_secrets_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawWithSecrets> {
    Ok((
        read_meta(row)?,
        row.get(14)?,
        row.get(15)?,
        row.get(16)?,
        row.get(17)?,
    ))
}

fn decode_with_secrets(
    raw: RawWithSecrets,
    keyring: &EventSecretKeyring,
    tolerate_unseal_failure: bool,
) -> Result<StoredWebhookWithSecrets, StoreError> {
    let (
        (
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
        ),
        secret_nonce,
        secret_ciphertext,
        bearer_nonce,
        bearer_ciphertext,
    ) = raw;
    let (events, filter) = decode_filter(&events_json, space_id, task_id, worker_id)?;
    if secret_nonce.is_some() != secret_ciphertext.is_some()
        || bearer_nonce.is_some() != bearer_ciphertext.is_some()
        || headers_nonce.is_some() != headers_ciphertext.is_some()
    {
        return Err(StoreError::corrupt(
            "stored webhook secret material is incomplete",
        ));
    }
    let secret = open_optional(
        keyring,
        secret_nonce,
        secret_ciphertext,
        EventSecretKeyring::open_webhook_secret,
        &id,
        tolerate_unseal_failure,
    )?;
    let bearer_token = open_optional(
        keyring,
        bearer_nonce,
        bearer_ciphertext,
        EventSecretKeyring::open_webhook_bearer,
        &id,
        tolerate_unseal_failure,
    )?;
    let headers_bytes = open_optional(
        keyring,
        headers_nonce,
        headers_ciphertext,
        EventSecretKeyring::open_webhook_headers,
        &id,
        tolerate_unseal_failure,
    )?;
    let (headers, header_names) = match headers_bytes {
        None => (BTreeMap::new(), Vec::new()),
        Some(bytes) => {
            let parsed = parse_headers_bytes(&bytes)?;
            let header_names = parsed.keys().cloned().collect();
            let headers = parsed
                .into_iter()
                .map(|(name, value)| (name, value.into_bytes()))
                .collect();
            (headers, header_names)
        }
    };
    Ok(StoredWebhookWithSecrets {
        webhook: StoredWebhook {
            id,
            url,
            events,
            filter,
            enabled: enabled != 0,
            has_secret: has_secret != 0,
            has_bearer_token: has_bearer_token != 0,
            has_headers: has_headers != 0,
            header_names,
            created_at_ms,
            updated_at_ms,
        },
        secret,
        bearer_token,
        headers,
    })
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
    let raw: Option<RawWithSecrets> = conn
        .query_row(
            &format!(
                "SELECT {META_COLUMNS}, secret_nonce, secret_ciphertext, bearer_nonce, \
                 bearer_ciphertext FROM webhooks WHERE id = ?1"
            ),
            params![id],
            read_with_secrets_row,
        )
        .optional()?;
    raw.map(|raw| decode_with_secrets(raw, keyring, tolerate_unseal_failure))
        .transpose()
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

/// List every dynamic webhook's match metadata without opening any sealed material.
pub(crate) fn list_webhook_candidates(
    conn: &Connection,
) -> Result<Vec<StoredWebhookCandidate>, StoreError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {CANDIDATE_COLUMNS} FROM webhooks ORDER BY id ASC"
    ))?;
    let rows = stmt.query_map([], read_candidate)?;
    let mut candidates = Vec::new();
    for row in rows {
        candidates.push(decode_candidate(row?)?);
    }
    Ok(candidates)
}

/// List the named dynamic webhooks with opened secret material for fan-out.
pub(crate) fn list_webhooks_with_secrets(
    conn: &Connection,
    keyring: &EventSecretKeyring,
    ids: &[String],
) -> Result<Vec<StoredWebhookWithSecrets>, StoreError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = std::iter::repeat_n("?", ids.len())
        .collect::<Vec<_>>()
        .join(",");
    let mut stmt = conn.prepare(&format!(
        "SELECT {META_COLUMNS}, secret_nonce, secret_ciphertext, bearer_nonce, \
         bearer_ciphertext FROM webhooks WHERE id IN ({placeholders}) ORDER BY id ASC"
    ))?;
    let rows = stmt.query_map(rusqlite::params_from_iter(ids), read_with_secrets_row)?;
    let mut loaded = Vec::with_capacity(ids.len());
    for row in rows {
        loaded.push(decode_with_secrets(row?, keyring, true)?);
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use rusqlite::Connection;

    use super::*;
    use crate::webhooks::types::NewWebhook;
    use crate::webhooks::write::create_webhook;

    #[test]
    fn candidate_listing_reads_only_match_metadata() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();
        let keyring = EventSecretKeyring::ephemeral();
        for id in ["alpha", "beta"] {
            create_webhook(
                &mut conn,
                &NewWebhook {
                    id: id.to_owned(),
                    url: format!("https://hooks.example.test/{id}"),
                    events: vec![EventName::TaskFailed],
                    filter: EventFilter::default(),
                    enabled: true,
                    secret: Some(b"secret".to_vec()),
                    bearer_token: Some(b"bearer".to_vec()),
                    headers: BTreeMap::from([("X-Test".to_owned(), "one".to_owned())]),
                },
                &keyring,
                10,
            )
            .unwrap();
        }
        conn.execute(
            "UPDATE webhooks SET secret_ciphertext = X'00', bearer_ciphertext = X'00', \
             headers_ciphertext = X'00'",
            [],
        )
        .unwrap();
        assert!(get_webhook_with_secrets(&conn, "alpha", &keyring).is_err());

        let (candidates, statements) =
            crate::test_support::count_statements(&conn, list_webhook_candidates).unwrap();
        assert_eq!(statements, 1);
        assert_eq!(
            candidates
                .iter()
                .map(|candidate| candidate.id.as_str())
                .collect::<Vec<_>>(),
            vec!["alpha", "beta"]
        );
        for column in [
            "secret_nonce",
            "secret_ciphertext",
            "bearer_nonce",
            "bearer_ciphertext",
            "headers_nonce",
            "headers_ciphertext",
        ] {
            let (_, matched) = crate::test_support::count_statements_containing(
                &conn,
                column,
                list_webhook_candidates,
            )
            .unwrap();
            assert_eq!(matched, 0, "candidate selection read {column}");
        }
    }

    #[test]
    fn matched_secret_reads_use_one_statement_for_multiple_webhooks() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();
        let keyring = EventSecretKeyring::ephemeral();
        for (id, secret, bearer, headers) in [
            (
                "gamma",
                None,
                Some(b"bearer-gamma".to_vec()),
                BTreeMap::new(),
            ),
            (
                "alpha",
                Some(b"secret-alpha".to_vec()),
                None,
                BTreeMap::from([("X-Alpha".to_owned(), "one".to_owned())]),
            ),
            (
                "beta",
                Some(b"secret-beta".to_vec()),
                Some(b"bearer-beta".to_vec()),
                BTreeMap::from([
                    ("X-Beta".to_owned(), "two".to_owned()),
                    ("X-Other".to_owned(), "three".to_owned()),
                ]),
            ),
        ] {
            create_webhook(
                &mut conn,
                &NewWebhook {
                    id: id.to_owned(),
                    url: format!("https://hooks.example.test/{id}"),
                    events: vec![EventName::TaskFailed],
                    filter: EventFilter::default(),
                    enabled: true,
                    secret,
                    bearer_token: bearer,
                    headers,
                },
                &keyring,
                10,
            )
            .unwrap();
        }

        let ids = vec!["alpha".to_owned(), "beta".to_owned(), "gamma".to_owned()];
        let (listed, statements) = crate::test_support::count_statements(&conn, |conn| {
            list_webhooks_with_secrets(conn, &keyring, &ids)
        })
        .unwrap();
        assert_eq!(statements, 1);
        assert_eq!(
            listed
                .iter()
                .map(|item| item.webhook.id.as_str())
                .collect::<Vec<_>>(),
            vec!["alpha", "beta", "gamma"]
        );
        assert_eq!(
            listed[0].secret.as_deref(),
            Some(b"secret-alpha".as_slice())
        );
        assert_eq!(listed[0].webhook.header_names, vec!["X-Alpha".to_owned()]);
        assert_eq!(
            listed[1].bearer_token.as_deref(),
            Some(b"bearer-beta".as_slice())
        );
        assert_eq!(
            listed[1].webhook.header_names,
            vec!["X-Beta".to_owned(), "X-Other".to_owned()]
        );
        assert_eq!(listed[2].secret, None);
        assert_eq!(
            listed[2].bearer_token.as_deref(),
            Some(b"bearer-gamma".as_slice())
        );

        let (empty, statements) = crate::test_support::count_statements(&conn, |conn| {
            list_webhooks_with_secrets(conn, &keyring, &[])
        })
        .unwrap();
        assert_eq!(statements, 0);
        assert!(empty.is_empty());

        let (single, statements) = crate::test_support::count_statements(&conn, |conn| {
            get_webhook_with_secrets(conn, "beta", &keyring)
        })
        .unwrap();
        assert_eq!(statements, 1);
        let single = single.unwrap();
        assert_eq!(single.webhook.id, "beta");
        assert_eq!(
            single.headers.get("X-Beta").map(Vec::as_slice),
            Some(b"two".as_slice())
        );
    }
}
