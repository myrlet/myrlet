//! Distinct Myrlet V1 identity types.

use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;

/// Maximum Slot count per Worker. Slots are `slot-1` … `slot-N` where `N <= MAX_SLOTS`.
pub const MAX_SLOTS: u16 = 256;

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

            pub fn into_inner(self) -> String {
                self.0
            }

            pub fn is_valid_segment(&self) -> bool {
                !self.0.is_empty()
                    && self.0.len() <= 128
                    && self.0 != "."
                    && self.0 != ".."
                    && self
                        .0
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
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
    /// Durable logical unit of work owned by Hub; the single identity of a handoff.
    TaskId
);
define_id!(
    /// Enrolled machine identity (`wkr_` + 12 Crockford Base32 chars).
    WorkerId
);
define_id!(
    /// One of a Worker's derived `slot-1` … `slot-N` execution/concurrency units.
    SlotId
);
define_id!(
    /// Stable identifier of one logical Workspace.
    WorkspaceId
);
define_id!(
    /// Opaque Worker-local handle to one submitted Harness process.
    ExecutionRef
);

/// Maximum Workspace identifier length in characters.
pub const MAX_WORKSPACE_ID_CHARS: usize = 64;

/// Whether `raw` is a stable Workspace identifier: ASCII token, 1–64 characters.
pub fn is_workspace_id(raw: &str) -> bool {
    !raw.is_empty()
        && raw != "."
        && raw != ".."
        && raw.len() <= MAX_WORKSPACE_ID_CHARS
        && raw.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'+' | b'-')
        })
}

impl WorkspaceId {
    /// Whether this value is a stable Workspace identifier.
    pub fn is_canonical(&self) -> bool {
        is_workspace_id(&self.0)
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

const CROCKFORD_BASE32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

impl WorkerId {
    /// Generate a random Worker ID formatted as `wkr_` + 12 Crockford Base32 chars (60 bits).
    pub fn generate() -> Self {
        let mut seed = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut seed);
        let digest = Sha256::digest(seed);
        let mut bits: u64 = 0;
        for byte in &digest[..8] {
            bits = (bits << 8) | u64::from(*byte);
        }
        bits >>= 4; // keep 60 bits

        let mut out = String::with_capacity(16);
        out.push_str("wkr_");
        for shift in (0..12).rev() {
            let idx = ((bits >> (shift * 5)) & 0x1f) as usize;
            out.push(CROCKFORD_BASE32[idx] as char);
        }
        Self(out)
    }

    /// Check canonical `wkr_` + 12 Crockford Base32 format.
    pub fn is_canonical(&self) -> bool {
        let Some(suffix) = self.0.strip_prefix("wkr_") else {
            return false;
        };
        suffix.len() == 12 && suffix.bytes().all(|b| CROCKFORD_BASE32.contains(&b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_worker_id_is_canonical() {
        let id = WorkerId::generate();
        assert!(id.is_canonical(), "unexpected worker id: {id}");
        assert!(id.is_valid_segment());
    }

    #[test]
    fn id_segment_validation_rejects_traversal() {
        assert!(!TaskId::new("..").is_valid_segment());
        assert!(!TaskId::new("a/b").is_valid_segment());
        assert!(TaskId::new("task_01-a.b").is_valid_segment());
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
