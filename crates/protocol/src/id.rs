//! Distinct Myrlet pre-release identity types.
//!
//! `TaskId` and `WorkerId` share one opaque canonical format: exactly 16 uppercase
//! Crockford Base32 characters (80 cryptographically random bits) with no prefix,
//! separator, timestamp, or embedded metadata. Consumers must treat both as opaque
//! values and must not derive meaning from their characters.

use rand::RngCore;
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// Validation failure for one canonical 16-character identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("expected exactly 16 uppercase Crockford Base32 characters")]
pub struct InvalidId;

/// Maximum Slot count per Worker. Slots are `slot-1` … `slot-N` where `N <= MAX_SLOTS`.
pub const MAX_SLOTS: u16 = 256;

/// Length of every canonical `TaskId`, `WorkerId`, and `ScheduleId`, in characters.
pub const CANONICAL_ID_CHARS: usize = 16;

/// Crockford Base32: digits plus the letters without `I`, `L`, `O`, or `U`.
const CROCKFORD_BASE32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Generate one canonical identifier: 80 random bits encoded as 16 Crockford Base32 chars.
fn generate_canonical_id() -> String {
    let mut bytes = [0u8; 10];
    rand::thread_rng().fill_bytes(&mut bytes);
    let mut value = 0u128;
    for byte in bytes {
        value = (value << 8) | u128::from(byte);
    }
    let mut out = String::with_capacity(CANONICAL_ID_CHARS);
    for shift in (0..CANONICAL_ID_CHARS).rev() {
        let index = ((value >> (shift * 5)) & 0x1f) as usize;
        out.push(char::from(CROCKFORD_BASE32[index]));
    }
    out
}

fn validate_canonical_id(raw: &str) -> Result<(), InvalidId> {
    if raw.len() == CANONICAL_ID_CHARS && raw.bytes().all(|byte| CROCKFORD_BASE32.contains(&byte)) {
        Ok(())
    } else {
        Err(InvalidId)
    }
}

macro_rules! define_canonical_id {
    ($(#[$meta:meta])* $name:ident, $field:literal) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            /// Validate and construct one canonical identifier.
            pub fn new(value: impl AsRef<str>) -> Result<Self, InvalidId> {
                let value = value.as_ref();
                validate_canonical_id(value)?;
                Ok(Self(value.to_owned()))
            }

            /// Parse one canonical identifier.
            pub fn parse(value: &str) -> Result<Self, InvalidId> {
                Self::new(value)
            }

            /// Generate a new random canonical identifier.
            pub fn generate() -> Self {
                Self(generate_canonical_id())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl FromStr for $name {
            type Err = InvalidId;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::new(value)
            }
        }

        impl TryFrom<String> for $name {
            type Error = InvalidId;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                validate_canonical_id(&value)?;
                Ok(Self(value))
            }
        }

        impl TryFrom<&str> for $name {
            type Error = InvalidId;

            fn try_from(value: &str) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                let raw = String::deserialize(deserializer)?;
                Self::try_from(raw).map_err(|error| {
                    serde::de::Error::custom(format_args!("invalid `{}`: {error}", $field))
                })
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

define_canonical_id!(
    /// Durable logical unit of work owned by Hub; the single identity of a handoff.
    TaskId,
    "taskId"
);
define_canonical_id!(
    /// Stable identity of one standalone Schedule.
    ScheduleId,
    "scheduleId"
);
define_canonical_id!(
    /// Enrolled machine identity, independent of hardware, hostname, or display name.
    WorkerId,
    "workerId"
);

macro_rules! define_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(value)
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.to_string())
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

define_id!(
    /// One of a Worker's derived `slot-1` … `slot-N` execution/concurrency units.
    SlotId
);
define_id!(
    /// Stable identifier of one logical Space.
    SpaceId
);
define_id!(
    /// Opaque Worker-local handle to one submitted Harness process.
    ExecutionRef
);

/// Maximum Space identifier length in characters.
pub const MAX_SPACE_ID_CHARS: usize = 64;

/// Whether `raw` is a stable Space identifier: ASCII token, 1–64 characters.
pub fn is_space_id(raw: &str) -> bool {
    !raw.is_empty()
        && raw != "."
        && raw != ".."
        && raw.len() <= MAX_SPACE_ID_CHARS
        && raw.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'+' | b'-')
        })
}

impl SpaceId {
    /// Whether this value is a stable Space identifier.
    pub fn is_canonical(&self) -> bool {
        is_space_id(&self.0)
    }
}

impl SlotId {
    /// The 1-based Slot index, when this is a canonical `slot-1` … `slot-256` value.
    pub fn index(&self) -> Option<u16> {
        let digits = self.0.strip_prefix("slot-")?;
        if digits.is_empty()
            || digits.len() > 3
            || digits.starts_with('0')
            || !digits.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        let index: u16 = digits.parse().ok()?;
        (1..=MAX_SLOTS).contains(&index).then_some(index)
    }

    /// Whether this is a canonical `slot-1` … `slot-N` value the Hub may accept.
    pub fn is_canonical(&self) -> bool {
        self.index().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const CANONICAL: &[&str] = &["ABCDEFGHJKMNPQRS", "0000000000000000", "ABCDEFGHJKMNPQRT"];
    const INVALID: &[&str] = &[
        "00000000000000é",   // 16 bytes, non-ASCII
        "",                  // empty
        "7K3M9X2R5T8N4Q6",   // too short
        "7K3M9X2R5T8N4Q6PP", // too long
        "7k3m9x2r5t8n4q6p",  // lowercase
        "wkr_000000000000",  // legacy Worker prefix
        "task_01J8Z9K4W7",   // legacy Task prefix
        "7K3M9X2R5T8N4Q6I",  // Crockford excludes I
        "7K3M9X2R5T8N4Q6L",  // Crockford excludes L
        "000000000000000O",  // Crockford excludes O
        "000000000000000U",  // Crockford excludes U
        "000000000000000-",  // separator
    ];

    #[test]
    fn generated_ids_share_the_canonical_format() {
        let mut seen = HashSet::new();
        for _ in 0..1_000 {
            let task = TaskId::generate();
            let worker = WorkerId::generate();
            let schedule = ScheduleId::generate();
            for raw in [task.as_str(), worker.as_str(), schedule.as_str()] {
                assert_eq!(raw.len(), CANONICAL_ID_CHARS, "unexpected id: {raw}");
                assert!(
                    raw.bytes().all(|byte| CROCKFORD_BASE32.contains(&byte)),
                    "unexpected id: {raw}"
                );
            }
            assert!(seen.insert(task));
        }
    }

    #[test]
    fn construction_and_deserialization_require_the_canonical_format() {
        for raw in CANONICAL {
            let task = TaskId::new(raw).expect("canonical TaskId");
            let worker = WorkerId::new(raw).expect("canonical WorkerId");
            let schedule = ScheduleId::new(raw).expect("canonical ScheduleId");
            assert_eq!(task.as_str(), *raw);
            assert_eq!(worker.as_str(), *raw);
            assert_eq!(schedule.as_str(), *raw);
            let encoded = serde_json::to_string(raw).unwrap();
            assert_eq!(serde_json::to_string(&task).unwrap(), encoded);
            assert_eq!(serde_json::to_string(&worker).unwrap(), encoded);
            assert_eq!(serde_json::to_string(&schedule).unwrap(), encoded);
            assert_eq!(serde_json::from_str::<TaskId>(&encoded).unwrap(), task);
            assert_eq!(serde_json::from_str::<WorkerId>(&encoded).unwrap(), worker);
            assert_eq!(
                serde_json::from_str::<ScheduleId>(&encoded).unwrap(),
                schedule
            );
        }
        for raw in INVALID {
            assert!(TaskId::new(raw).is_err(), "{raw:?} must be rejected");
            assert!(WorkerId::new(raw).is_err(), "{raw:?} must be rejected");
            assert!(ScheduleId::new(raw).is_err(), "{raw:?} must be rejected");
            assert!(raw.parse::<TaskId>().is_err(), "{raw:?} must be rejected");
            assert!(raw.parse::<WorkerId>().is_err(), "{raw:?} must be rejected");
            assert!(
                raw.parse::<ScheduleId>().is_err(),
                "{raw:?} must be rejected"
            );
            let encoded = serde_json::to_string(raw).unwrap();
            assert_eq!(
                serde_json::from_str::<TaskId>(&encoded)
                    .unwrap_err()
                    .to_string(),
                format!("invalid `taskId`: {InvalidId}")
            );
            assert_eq!(
                serde_json::from_str::<WorkerId>(&encoded)
                    .unwrap_err()
                    .to_string(),
                format!("invalid `workerId`: {InvalidId}")
            );
            assert_eq!(
                serde_json::from_str::<ScheduleId>(&encoded)
                    .unwrap_err()
                    .to_string(),
                format!("invalid `scheduleId`: {InvalidId}")
            );
        }
    }

    #[test]
    fn slot_ids_are_bounded_one_based_canonical_values() {
        for (raw, index) in [("slot-1", 1), ("slot-9", 9), ("slot-256", 256)] {
            let slot = SlotId::new(raw);
            assert_eq!(slot.index(), Some(index));
            assert!(slot.is_canonical(), "{raw} must be canonical");
        }
        for invalid in [
            "",
            "slot-",
            "slot-0",
            "slot-257",
            "slot-01",
            "slot-1a",
            "slot-1000",
            "Slot-1",
            "slot_1",
        ] {
            let slot = SlotId::new(invalid);
            assert_eq!(slot.index(), None, "{invalid} must be rejected");
            assert!(!slot.is_canonical());
        }
    }
}
