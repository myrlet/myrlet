//! The single Security & Trust policy and runtime-overridable operational settings stored
//! in the `hub_settings` row.

use rusqlite::{params, Connection, Transaction};

use protocol::{
    HubEventEnvelope, McpMode, RuntimeSetting, RuntimeSettingSource, RuntimeSettingUpdate,
    RuntimeSettings, RuntimeSettingsDefaults, SecurityTrustSettings, UpdateRuntimeSettingsRequest,
    UpdateSecurityTrustRequest,
};

use crate::error::StoreError;
use crate::events::invalidation;

/// Shared settings invalidation kind. Runtime settings updates reuse this existing event
/// kind so existing SSE/Web/MCP consumers revalidate authority without adding a wire kind.
pub const EVENT_SECURITY_TRUST_UPDATED: &str = "settings.security_trust";

/// Read the stored policy; the schema always seeds the singleton row.
pub fn load_settings(conn: &Connection) -> Result<SecurityTrustSettings, StoreError> {
    let require_worker_approval: i64 = conn.query_row(
        "SELECT require_worker_approval FROM hub_settings WHERE singleton = 1",
        [],
        |row| row.get(0),
    )?;
    Ok(SecurityTrustSettings {
        require_worker_approval: require_worker_approval != 0,
    })
}

fn write_settings(tx: &Transaction<'_>, settings: SecurityTrustSettings) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE hub_settings SET require_worker_approval = ?1 WHERE singleton = 1",
        params![i64::from(settings.require_worker_approval)],
    )?;
    Ok(())
}

/// Merge a settings patch over the stored policy. Policies never act retroactively.
pub fn update_settings(
    conn: &mut Connection,
    request: &UpdateSecurityTrustRequest,
    now_ms: i64,
) -> Result<(SecurityTrustSettings, HubEventEnvelope), StoreError> {
    let tx = conn.transaction()?;
    let current = load_settings(&tx)?;
    let next = request.clone().merged_over(current);
    write_settings(&tx, next)?;
    let event = invalidation(
        EVENT_SECURITY_TRUST_UPDATED,
        serde_json::json!({
            "requireWorkerApproval": next.require_worker_approval,
        }),
        now_ms,
    );
    tx.commit()?;
    Ok((next, event))
}

/// Nullable overrides stored in `hub_settings`; `None` falls back to the startup default.
#[derive(Debug, Default)]
struct RuntimeOverrides {
    archive_retention_days: Option<u64>,
    mcp_mode: Option<McpMode>,
    mcp_allow_admin_token: Option<bool>,
    mcp_oauth_allowed_subjects: Option<Vec<String>>,
    mcp_oauth_allowed_emails: Option<Vec<String>>,
}

fn load_runtime_overrides(conn: &Connection) -> Result<RuntimeOverrides, StoreError> {
    let row = conn.query_row(
        "SELECT archive_retention_days, mcp_mode, mcp_allow_admin_token, \
                mcp_oauth_allowed_subjects_json, mcp_oauth_allowed_emails_json \
         FROM hub_settings WHERE singleton = 1",
        [],
        |row| {
            Ok((
                row.get::<_, Option<i64>>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        },
    )?;
    let archive_retention_days = row
        .0
        .map(|days| {
            u64::try_from(days)
                .map_err(|_| StoreError::corrupt("stored archive_retention_days is negative"))
        })
        .transpose()?;
    let mcp_mode = row
        .1
        .map(|raw| {
            McpMode::parse(&raw)
                .ok_or_else(|| StoreError::corrupt("stored mcp_mode is not a known mode"))
        })
        .transpose()?;
    let mcp_allow_admin_token = row.2.map(|value| value != 0);
    let mcp_oauth_allowed_subjects = decode_allowlist(row.3.as_deref(), "subjects")?;
    let mcp_oauth_allowed_emails = decode_allowlist(row.4.as_deref(), "emails")?;
    Ok(RuntimeOverrides {
        archive_retention_days,
        mcp_mode,
        mcp_allow_admin_token,
        mcp_oauth_allowed_subjects,
        mcp_oauth_allowed_emails,
    })
}

fn decode_allowlist(raw: Option<&str>, label: &str) -> Result<Option<Vec<String>>, StoreError> {
    raw.map(|text| {
        serde_json::from_str(text).map_err(|_| {
            StoreError::corrupt(format!(
                "stored mcp_oauth_allowed_{label}_json is invalid JSON"
            ))
        })
    })
    .transpose()
}

fn setting<T: Clone>(override_value: Option<T>, default: T) -> RuntimeSetting<T> {
    match override_value {
        Some(value) => RuntimeSetting {
            value,
            default,
            source: RuntimeSettingSource::Override,
        },
        None => RuntimeSetting {
            value: default.clone(),
            default,
            source: RuntimeSettingSource::Default,
        },
    }
}

fn effective_settings(
    overrides: &RuntimeOverrides,
    defaults: &RuntimeSettingsDefaults,
) -> RuntimeSettings {
    RuntimeSettings {
        archive_retention_days: match overrides.archive_retention_days {
            Some(days) => RuntimeSetting {
                value: Some(days),
                default: defaults.archive_retention_days,
                source: RuntimeSettingSource::Override,
            },
            None => RuntimeSetting {
                value: defaults.archive_retention_days,
                default: defaults.archive_retention_days,
                source: RuntimeSettingSource::Default,
            },
        },
        mcp_mode: setting(overrides.mcp_mode, defaults.mcp_mode),
        mcp_allow_admin_token: setting(
            overrides.mcp_allow_admin_token,
            defaults.mcp_allow_admin_token,
        ),
        mcp_oauth_allowed_subjects: setting(
            overrides.mcp_oauth_allowed_subjects.clone(),
            defaults.mcp_oauth_allowed_subjects.clone(),
        ),
        mcp_oauth_allowed_emails: setting(
            overrides.mcp_oauth_allowed_emails.clone(),
            defaults.mcp_oauth_allowed_emails.clone(),
        ),
    }
}

/// Read the effective runtime settings by resolving stored overrides over startup defaults.
pub fn load_runtime_settings(
    conn: &Connection,
    defaults: &RuntimeSettingsDefaults,
) -> Result<RuntimeSettings, StoreError> {
    let overrides = load_runtime_overrides(conn)?;
    Ok(effective_settings(&overrides, defaults))
}

fn validate_allowlist(field: &str, values: &[String]) -> Result<(), StoreError> {
    if values.iter().any(|value| value.trim().is_empty()) {
        return Err(StoreError::invalid(format!(
            "{field} must not contain blank entries"
        )));
    }
    Ok(())
}

fn write_runtime_overrides(
    tx: &Transaction<'_>,
    overrides: &RuntimeOverrides,
) -> Result<(), StoreError> {
    let subjects = overrides
        .mcp_oauth_allowed_subjects
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    let emails = overrides
        .mcp_oauth_allowed_emails
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    tx.execute(
        "UPDATE hub_settings SET \
            archive_retention_days = ?1, \
            mcp_mode = ?2, \
            mcp_allow_admin_token = ?3, \
            mcp_oauth_allowed_subjects_json = ?4, \
            mcp_oauth_allowed_emails_json = ?5 \
         WHERE singleton = 1",
        params![
            overrides
                .archive_retention_days
                .map(i64::try_from)
                .transpose()
                .map_err(|_| StoreError::invalid("archiveRetentionDays is out of range"))?,
            overrides.mcp_mode.map(McpMode::as_str),
            overrides.mcp_allow_admin_token.map(i64::from),
            subjects,
            emails,
        ],
    )?;
    Ok(())
}

/// Apply one runtime settings patch in a single transaction and publish a settings
/// invalidation so live SSE/MCP streams revalidate authority.
pub fn update_runtime_settings(
    conn: &mut Connection,
    request: &UpdateRuntimeSettingsRequest,
    defaults: &RuntimeSettingsDefaults,
    now_ms: i64,
) -> Result<(RuntimeSettings, HubEventEnvelope), StoreError> {
    if request.is_empty() {
        return Err(StoreError::invalid(
            "at least one runtime setting field is required",
        ));
    }
    let tx = conn.transaction()?;
    let mut overrides = load_runtime_overrides(&tx)?;
    let mut changed_fields = Vec::new();
    let mut touched_allowlist = false;

    let archive_retention_days = request.archive_retention_days.clone();
    if let RuntimeSettingUpdate::Set(days) = &archive_retention_days {
        if *days == 0 {
            return Err(StoreError::invalid(
                "archiveRetentionDays must be a positive number of days",
            ));
        }
        changed_fields.push("archiveRetentionDays");
    } else if matches!(archive_retention_days, RuntimeSettingUpdate::Reset) {
        changed_fields.push("archiveRetentionDays");
    }
    overrides.archive_retention_days =
        archive_retention_days.apply(overrides.archive_retention_days);

    let mcp_mode = request.mcp_mode.clone();
    if !mcp_mode.is_unchanged() {
        changed_fields.push("mcpMode");
    }
    overrides.mcp_mode = mcp_mode.apply(overrides.mcp_mode);

    let mcp_allow_admin_token = request.mcp_allow_admin_token.clone();
    if !mcp_allow_admin_token.is_unchanged() {
        changed_fields.push("mcpAllowAdminToken");
    }
    overrides.mcp_allow_admin_token = mcp_allow_admin_token.apply(overrides.mcp_allow_admin_token);

    let mcp_oauth_allowed_subjects = request.mcp_oauth_allowed_subjects.clone();
    if !mcp_oauth_allowed_subjects.is_unchanged() {
        touched_allowlist = true;
        changed_fields.push("mcpOAuthAllowedSubjects");
    }
    if let RuntimeSettingUpdate::Set(values) = &mcp_oauth_allowed_subjects {
        validate_allowlist("mcpOAuthAllowedSubjects", values)?;
    }
    overrides.mcp_oauth_allowed_subjects =
        mcp_oauth_allowed_subjects.apply(overrides.mcp_oauth_allowed_subjects);

    let mcp_oauth_allowed_emails = request.mcp_oauth_allowed_emails.clone();
    if !mcp_oauth_allowed_emails.is_unchanged() {
        touched_allowlist = true;
        changed_fields.push("mcpOAuthAllowedEmails");
    }
    if let RuntimeSettingUpdate::Set(values) = &mcp_oauth_allowed_emails {
        validate_allowlist("mcpOAuthAllowedEmails", values)?;
    }
    overrides.mcp_oauth_allowed_emails =
        mcp_oauth_allowed_emails.apply(overrides.mcp_oauth_allowed_emails);

    let next = effective_settings(&overrides, defaults);
    if defaults.mcp_oauth_configured
        && touched_allowlist
        && next.mcp_oauth_allowed_subjects.value.is_empty()
        && next.mcp_oauth_allowed_emails.value.is_empty()
    {
        return Err(StoreError::invalid(
            "mcp.oauth.allowedSubjects and mcp.oauth.allowedEmails cannot both be empty when OAuth is enabled",
        ));
    }

    write_runtime_overrides(&tx, &overrides)?;
    let event = invalidation(
        EVENT_SECURITY_TRUST_UPDATED,
        serde_json::json!({ "changedFields": changed_fields }),
        now_ms,
    );
    tx.commit()?;
    Ok((next, event))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> RuntimeSettingsDefaults {
        RuntimeSettingsDefaults {
            archive_retention_days: Some(7),
            mcp_mode: McpMode::ReadOnly,
            mcp_allow_admin_token: false,
            mcp_oauth_allowed_subjects: vec!["alice".to_owned()],
            mcp_oauth_allowed_emails: vec![],
            mcp_oauth_configured: true,
        }
    }

    fn store() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();
        conn
    }

    #[test]
    fn runtime_settings_start_from_startup_defaults() {
        let conn = store();
        let settings = load_runtime_settings(&conn, &defaults()).unwrap();
        assert_eq!(settings.archive_retention_days.value, Some(7));
        assert_eq!(
            settings.archive_retention_days.source,
            RuntimeSettingSource::Default
        );
        assert_eq!(settings.mcp_mode.value, McpMode::ReadOnly);
        assert!(!settings.mcp_allow_admin_token.value);
        assert_eq!(settings.mcp_oauth_allowed_subjects.value, vec!["alice"]);
    }

    #[test]
    fn retention_overflow_rejects_the_entire_patch_instead_of_clamping() {
        let mut conn = store();
        let request = serde_json::from_value(serde_json::json!({
            "archiveRetentionDays": i64::MAX as u64 + 1, "mcpMode": "full"
        }))
        .unwrap();
        let before = load_runtime_settings(&conn, &defaults()).unwrap();
        assert!(update_runtime_settings(&mut conn, &request, &defaults(), 10).is_err());
        assert_eq!(load_runtime_settings(&conn, &defaults()).unwrap(), before);
    }

    #[test]
    fn runtime_updates_override_and_reset_per_field() {
        let mut conn = store();
        let request: UpdateRuntimeSettingsRequest = serde_json::from_str(
            r#"{"archiveRetentionDays":30,"mcpMode":"full","mcpAllowAdminToken":true,"mcpOAuthAllowedSubjects":["bob"],"mcpOAuthAllowedEmails":["carol@example.test"]}"#,
        )
        .unwrap();
        let (updated, event) =
            update_runtime_settings(&mut conn, &request, &defaults(), 10).unwrap();
        assert_eq!(event.kind, EVENT_SECURITY_TRUST_UPDATED);
        assert_eq!(updated.archive_retention_days.value, Some(30));
        assert_eq!(
            updated.archive_retention_days.source,
            RuntimeSettingSource::Override
        );
        assert_eq!(updated.mcp_mode.value, McpMode::Full);
        assert!(updated.mcp_allow_admin_token.value);
        assert_eq!(updated.mcp_oauth_allowed_subjects.value, vec!["bob"]);
        assert_eq!(
            updated.mcp_oauth_allowed_emails.value,
            vec!["carol@example.test"]
        );

        // Reset every field back to the startup defaults with explicit nulls.
        let reset: UpdateRuntimeSettingsRequest = serde_json::from_str(
            r#"{"archiveRetentionDays":null,"mcpMode":null,"mcpAllowAdminToken":null,"mcpOAuthAllowedSubjects":null,"mcpOAuthAllowedEmails":null}"#,
        )
        .unwrap();
        let (reset, _) = update_runtime_settings(&mut conn, &reset, &defaults(), 20).unwrap();
        assert_eq!(reset, load_runtime_settings(&conn, &defaults()).unwrap());
        assert_eq!(reset.archive_retention_days.value, Some(7));
        assert_eq!(
            reset.archive_retention_days.source,
            RuntimeSettingSource::Default
        );
        assert_eq!(reset.mcp_mode.value, McpMode::ReadOnly);
        assert_eq!(reset.mcp_oauth_allowed_subjects.value, vec!["alice"]);
        assert!(reset.mcp_oauth_allowed_emails.value.is_empty());
    }

    #[test]
    fn runtime_updates_reject_invalid_values_and_empty_oauth_allowlist() {
        let mut conn = store();
        for body in [
            r#"{"archiveRetentionDays":0}"#,
            r#"{"mcpOAuthAllowedSubjects":[""]}"#,
            r#"{"mcpOAuthAllowedEmails":["  "]}"#,
            r#"{}"#,
        ] {
            let request: UpdateRuntimeSettingsRequest = serde_json::from_str(body).unwrap();
            let error = update_runtime_settings(&mut conn, &request, &defaults(), 10).unwrap_err();
            assert!(
                matches!(error, StoreError::InvalidInput(_)),
                "{body}: {error}"
            );
        }
        let clear_both: UpdateRuntimeSettingsRequest =
            serde_json::from_str(r#"{"mcpOAuthAllowedSubjects":[],"mcpOAuthAllowedEmails":[]}"#)
                .unwrap();
        let error = update_runtime_settings(&mut conn, &clear_both, &defaults(), 10).unwrap_err();
        assert!(
            error.to_string().contains("cannot both be empty"),
            "{error}"
        );
        // Failed updates never partially commit.
        assert_eq!(
            load_runtime_settings(&conn, &defaults()).unwrap(),
            effective_settings(&RuntimeOverrides::default(), &defaults())
        );
    }

    #[test]
    fn clearing_the_oauth_allowlist_is_allowed_when_oauth_is_not_configured() {
        let mut conn = store();
        let mut defaults = defaults();
        defaults.mcp_oauth_configured = false;
        let request: UpdateRuntimeSettingsRequest =
            serde_json::from_str(r#"{"mcpOAuthAllowedSubjects":[],"mcpOAuthAllowedEmails":[]}"#)
                .unwrap();
        let (updated, _) = update_runtime_settings(&mut conn, &request, &defaults, 10).unwrap();
        assert!(updated.mcp_oauth_allowed_subjects.value.is_empty());
        assert!(updated.mcp_oauth_allowed_emails.value.is_empty());
    }
}
