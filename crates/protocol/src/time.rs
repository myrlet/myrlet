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

/// Format one Unix-millisecond instant as whole-second RFC 3339 UTC (`YYYY-MM-DDTHH:MM:SSZ`).
///
/// Whole seconds keep the wire timestamp deterministic across retries and attempts. Instants
/// before the Unix epoch clamp to it rather than wrap into a misleading future date.
pub fn format_rfc3339_utc(ms: i64) -> String {
    let total_secs = ms.max(0) / 1_000;
    let days = total_secs / 86_400;
    let seconds_of_day = total_secs % 86_400;
    let (year, month, day) = civil_date_from_days(days);
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Convert days since 1970-01-01 to a proleptic Gregorian civil date.
///
/// Howard Hinnant's `civil_from_days` algorithm, with floor division for pre-epoch days.
fn civil_date_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32;
    let year = if month <= 2 { year + 1 } else { year };
    (year, month, day)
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
    fn rfc3339_utc_formats_whole_seconds_and_clamps_the_epoch() {
        assert_eq!(format_rfc3339_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_rfc3339_utc(-1), "1970-01-01T00:00:00Z");
        assert_eq!(format_rfc3339_utc(999), "1970-01-01T00:00:00Z");
        assert_eq!(format_rfc3339_utc(1_000), "1970-01-01T00:00:01Z");
        assert_eq!(
            format_rfc3339_utc(1_797_843_350_303),
            "2026-12-21T08:55:50Z"
        );
        assert_eq!(
            format_rfc3339_utc(1_788_624_000_000),
            "2026-09-05T16:00:00Z"
        );
        assert_eq!(
            format_rfc3339_utc(951_782_400_000),
            "2000-02-29T00:00:00Z"
        );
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
