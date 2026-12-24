//! Hub runtime-configurable operational settings: wire DTOs and update semantics.
//!
//! `hub_settings` stores nullable overrides; a NULL column falls back to the startup default
//! resolved from `hub.yaml` (or the built-in default when the file omits the key).

use std::fmt;
use std::marker::PhantomData;

use serde::de::{self, Deserializer, Visitor};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};

use crate::McpMode;

/// Where the effective value of one runtime setting came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeSettingSource {
    /// A non-NULL runtime override stored in `hub_settings`.
    Override,
    /// The startup default from `hub.yaml` or the built-in default.
    Default,
}

impl RuntimeSettingSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Override => "override",
            Self::Default => "default",
        }
    }
}

/// One effective runtime setting together with its startup default and current source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeSetting<T> {
    pub value: T,
    pub default: T,
    pub source: RuntimeSettingSource,
}

/// The startup defaults a Hub resolves once from `hub.yaml` and the built-in defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeSettingsDefaults {
    pub archive_retention_days: Option<u64>,
    pub mcp_mode: McpMode,
    pub mcp_allow_admin_token: bool,
    pub mcp_oauth_allowed_subjects: Vec<String>,
    pub mcp_oauth_allowed_emails: Vec<String>,
    /// Whether `mcp.oauth` is configured in `hub.yaml`; when true the OAuth allowlist must
    /// never be updated to two empty lists (fail-closed).
    pub mcp_oauth_configured: bool,
}

/// `GET /v1/settings/runtime` response: the current effective runtime settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeSettings {
    pub archive_retention_days: RuntimeSetting<Option<u64>>,
    pub mcp_mode: RuntimeSetting<McpMode>,
    pub mcp_allow_admin_token: RuntimeSetting<bool>,
    #[serde(rename = "mcpOAuthAllowedSubjects")]
    pub mcp_oauth_allowed_subjects: RuntimeSetting<Vec<String>>,
    #[serde(rename = "mcpOAuthAllowedEmails")]
    pub mcp_oauth_allowed_emails: RuntimeSetting<Vec<String>>,
}

/// One field update in a `PATCH /v1/settings/runtime` request.
///
/// An omitted field is `Unchanged`; JSON `null` resets the stored override so the setting
/// falls back to its startup default; any other value sets the override.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum RuntimeSettingUpdate<T> {
    #[default]
    Unchanged,
    Reset,
    Set(T),
}

impl<T> RuntimeSettingUpdate<T> {
    pub fn is_unchanged(&self) -> bool {
        matches!(self, Self::Unchanged)
    }

    /// Apply this update to the current stored override.
    pub fn apply(self, current: Option<T>) -> Option<T> {
        match self {
            Self::Unchanged => current,
            Self::Reset => None,
            Self::Set(value) => Some(value),
        }
    }
}

impl<T: Serialize> Serialize for RuntimeSettingUpdate<T> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            Self::Unchanged | Self::Reset => serializer.serialize_none(),
            Self::Set(value) => serializer.serialize_some(value),
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for RuntimeSettingUpdate<T> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct UpdateVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for UpdateVisitor<T> {
            type Value = RuntimeSettingUpdate<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a setting value or null")
            }

            fn visit_none<E>(self) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(RuntimeSettingUpdate::Reset)
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(RuntimeSettingUpdate::Reset)
            }

            fn visit_some<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
            where
                D: Deserializer<'de>,
            {
                T::deserialize(deserializer).map(RuntimeSettingUpdate::Set)
            }
        }

        deserializer.deserialize_option(UpdateVisitor(PhantomData))
    }
}

/// `PATCH /v1/settings/runtime` request; omitted fields stay unchanged and `null` resets
/// that field to its startup default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateRuntimeSettingsRequest {
    #[serde(default, skip_serializing_if = "RuntimeSettingUpdate::is_unchanged")]
    pub archive_retention_days: RuntimeSettingUpdate<u64>,
    #[serde(default, skip_serializing_if = "RuntimeSettingUpdate::is_unchanged")]
    pub mcp_mode: RuntimeSettingUpdate<McpMode>,
    #[serde(default, skip_serializing_if = "RuntimeSettingUpdate::is_unchanged")]
    pub mcp_allow_admin_token: RuntimeSettingUpdate<bool>,
    #[serde(
        rename = "mcpOAuthAllowedSubjects",
        default,
        skip_serializing_if = "RuntimeSettingUpdate::is_unchanged"
    )]
    pub mcp_oauth_allowed_subjects: RuntimeSettingUpdate<Vec<String>>,
    #[serde(
        rename = "mcpOAuthAllowedEmails",
        default,
        skip_serializing_if = "RuntimeSettingUpdate::is_unchanged"
    )]
    pub mcp_oauth_allowed_emails: RuntimeSettingUpdate<Vec<String>>,
}

impl UpdateRuntimeSettingsRequest {
    /// Whether every field was omitted.
    pub fn is_empty(&self) -> bool {
        self.archive_retention_days.is_unchanged()
            && self.mcp_mode.is_unchanged()
            && self.mcp_allow_admin_token.is_unchanged()
            && self.mcp_oauth_allowed_subjects.is_unchanged()
            && self.mcp_oauth_allowed_emails.is_unchanged()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn update_request_distinguishes_omitted_null_and_set() {
        let request: UpdateRuntimeSettingsRequest = serde_json::from_str(
            r#"{"archiveRetentionDays":30,"mcpMode":null,"mcpAllowAdminToken":true,"mcpOAuthAllowedSubjects":["alice"],"mcpOAuthAllowedEmails":null}"#,
        )
        .unwrap();
        assert_eq!(
            request.archive_retention_days,
            RuntimeSettingUpdate::Set(30)
        );
        assert_eq!(request.mcp_mode, RuntimeSettingUpdate::Reset);
        assert_eq!(
            request.mcp_allow_admin_token,
            RuntimeSettingUpdate::Set(true)
        );
        assert_eq!(
            request.mcp_oauth_allowed_subjects,
            RuntimeSettingUpdate::Set(vec!["alice".to_owned()])
        );
        assert_eq!(
            request.mcp_oauth_allowed_emails,
            RuntimeSettingUpdate::Reset
        );

        let empty: UpdateRuntimeSettingsRequest = serde_json::from_str("{}").unwrap();
        assert!(empty.is_empty());
        assert_eq!(empty.mcp_mode, RuntimeSettingUpdate::Unchanged);
        assert_eq!(
            serde_json::to_value(UpdateRuntimeSettingsRequest {
                mcp_mode: RuntimeSettingUpdate::Reset,
                ..Default::default()
            })
            .unwrap(),
            serde_json::json!({"mcpMode": null})
        );
        assert!(
            serde_json::from_str::<UpdateRuntimeSettingsRequest>(r#"{"unknown":true}"#).is_err()
        );
    }

    #[test]
    fn runtime_settings_serialize_effective_default_and_source() {
        let settings = RuntimeSettings {
            archive_retention_days: RuntimeSetting {
                value: Some(30),
                default: None,
                source: RuntimeSettingSource::Override,
            },
            mcp_mode: RuntimeSetting {
                value: McpMode::LightActions,
                default: McpMode::ReadOnly,
                source: RuntimeSettingSource::Override,
            },
            mcp_allow_admin_token: RuntimeSetting {
                value: false,
                default: false,
                source: RuntimeSettingSource::Default,
            },
            mcp_oauth_allowed_subjects: RuntimeSetting {
                value: vec!["alice".to_owned()],
                default: vec![],
                source: RuntimeSettingSource::Override,
            },
            mcp_oauth_allowed_emails: RuntimeSetting {
                value: vec![],
                default: vec![],
                source: RuntimeSettingSource::Default,
            },
        };
        let value = serde_json::to_value(&settings).unwrap();
        assert_eq!(value["archiveRetentionDays"]["value"], 30);
        assert_eq!(value["archiveRetentionDays"]["default"], Value::Null);
        assert_eq!(value["archiveRetentionDays"]["source"], "override");
        assert_eq!(value["mcpMode"]["value"], "light_actions");
        assert_eq!(value["mcpMode"]["default"], "read_only");
        assert_eq!(value["mcpAllowAdminToken"]["source"], "default");
        assert_eq!(
            value["mcpOAuthAllowedSubjects"]["value"],
            serde_json::json!(["alice"])
        );
    }
}
