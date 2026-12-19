//! Wall-clock timestamps shared by the Hub and Worker binaries.

use std::time::{SystemTime, UNIX_EPOCH};

/// Parse one positive duration with an explicit unit (`ms`, `s`, `m`, `h`, `d`, or `w`)
/// into milliseconds.
pub fn parse_positive_duration_ms(raw: &str) -> Result<u64, String> {
    if raw.is_empty() {
        return Err("duration must not be empty".to_string());
    }
    let digits_end = raw
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(raw.len());
    if digits_end == 0 {
        return Err(
            "duration must be a positive integer followed by ms, s, m, h, d, or w".to_string(),
        );
    }
    let unit_ms = duration_unit_ms(&raw[digits_end..])
        .ok_or_else(|| "duration must use one of the units ms, s, m, h, d, or w".to_string())?;
    let amount: u64 = raw[..digits_end]
        .parse()
        .map_err(|_| "duration is too large".to_string())?;
    if amount == 0 {
        return Err("duration must be positive".to_string());
    }
    amount
        .checked_mul(unit_ms)
        .ok_or_else(|| "duration is too large".to_string())
}

pub(crate) fn duration_unit_ms(unit: &str) -> Option<u64> {
    match unit {
        "ms" => Some(1),
        "s" => Some(1_000),
        "m" => Some(60_000),
        "h" => Some(3_600_000),
        "d" => Some(86_400_000),
        "w" => Some(604_800_000),
        _ => None,
    }
}

/// Current Unix time in milliseconds.
///
/// A time before the Unix epoch reads as `0`, and a value beyond `i64::MAX`
/// saturates rather than wrapping or falling back to an arbitrary instant.
pub fn now_ms() -> i64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    saturating_millis(millis)
}

fn saturating_millis(millis: u128) -> i64 {
    i64::try_from(millis).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shared conversion saturates at `i64::MAX` instead of wrapping or returning zero.
    #[test]
    fn milliseconds_saturate_at_the_wire_boundary() {
        assert_eq!(saturating_millis(0), 0);
        assert_eq!(saturating_millis(i64::MAX as u128), i64::MAX);
        assert_eq!(saturating_millis(i64::MAX as u128 + 1), i64::MAX);
        assert_eq!(saturating_millis(u128::MAX), i64::MAX);
    }

    /// The live clock is non-negative on every supported platform.
    #[test]
    fn the_shared_clock_is_non_negative() {
        assert!(now_ms() >= 0);
    }

    #[test]
    fn positive_durations_require_an_integer_and_known_unit() {
        assert_eq!(parse_positive_duration_ms("500ms").unwrap(), 500);
        assert_eq!(parse_positive_duration_ms("45s").unwrap(), 45_000);
        assert_eq!(parse_positive_duration_ms("30m").unwrap(), 1_800_000);
        assert_eq!(parse_positive_duration_ms("24h").unwrap(), 86_400_000);
        assert_eq!(parse_positive_duration_ms("7d").unwrap(), 604_800_000);
        assert_eq!(parse_positive_duration_ms("2w").unwrap(), 1_209_600_000);
        for invalid in [
            "",
            "0h",
            "24",
            "24x",
            "h",
            "1.5h",
            "-24h",
            "18446744073709551616ms",
        ] {
            assert!(parse_positive_duration_ms(invalid).is_err(), "{invalid:?}");
        }
    }
}
