//! Native Harness timestamp normalization for Activity observations.
//!
//! Only timestamps the Harness itself reports are projected. A numeric millisecond
//! field is accepted as-is when it is a nonnegative integer; Claude Code's RFC 3339
//! strings are parsed to Unix milliseconds. Anything malformed or absent stays unknown
//! instead of falling back to a Worker clock.

use serde_json::{Map, Value};

/// A nonnegative integer JSON value in Unix milliseconds.
pub(crate) fn ms_value(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_u64().and_then(|ms| i64::try_from(ms).ok()))
        .filter(|ms| *ms >= 0)
}

/// A named numeric millisecond field of a JSON object.
pub(crate) fn field_ms(obj: &Map<String, Value>, key: &str) -> Option<i64> {
    obj.get(key).and_then(ms_value)
}

/// A native timestamp value: Unix milliseconds or an RFC 3339 string.
pub(crate) fn time_value(value: &Value) -> Option<i64> {
    match value {
        Value::Number(_) => ms_value(value),
        Value::String(text) => parse_rfc3339_ms(text).filter(|ms| *ms >= 0),
        _ => None,
    }
}

/// Parse an RFC 3339 timestamp (`YYYY-MM-DDTHH:MM:SS[.fraction](Z|±HH:MM)`) to Unix ms.
pub(crate) fn parse_rfc3339_ms(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let year = digits(&bytes[0..4])?;
    let month = digits(&bytes[5..7])?;
    let day = digits(&bytes[8..10])?;
    let hour = digits(&bytes[11..13])?;
    let minute = digits(&bytes[14..16])?;
    let second = digits(&bytes[17..19])?;
    if !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let mut index = 19;
    let mut millis = 0i64;
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let start = index;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
        if index == start {
            return None;
        }
        let fraction = &bytes[start..index];
        for position in 0..3 {
            let digit = fraction
                .get(position)
                .map(|byte| i64::from(byte - b'0'))
                .unwrap_or(0);
            millis = millis * 10 + digit;
        }
    }
    let offset_seconds = match bytes.get(index) {
        Some(b'Z' | b'z') if index + 1 == bytes.len() => 0,
        Some(sign @ (b'+' | b'-')) if index + 6 == bytes.len() && bytes[index + 3] == b':' => {
            let offset_hour = digits(&bytes[index + 1..index + 3])?;
            let offset_minute = digits(&bytes[index + 4..index + 6])?;
            if offset_hour > 23 || offset_minute > 59 {
                return None;
            }
            let offset = i64::from(offset_hour * 3600 + offset_minute * 60);
            if *sign == b'+' {
                offset
            } else {
                -offset
            }
        }
        _ => return None,
    };
    let days = days_from_civil(i64::from(year), i64::from(month), i64::from(day));
    let seconds =
        days * 86_400 + i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second)
            - offset_seconds;
    seconds.checked_mul(1000)?.checked_add(millis)
}

fn digits(bytes: &[u8]) -> Option<u32> {
    let mut value = 0u32;
    for byte in bytes {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add(u32::from(byte - b'0'))?;
    }
    Some(value)
}

fn is_leap_year(year: u32) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rfc3339_utc_fraction_and_offsets() {
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_rfc3339_ms("2026-12-17T09:49:07.123Z"),
            Some(1_797_500_947_123)
        );
        assert_eq!(
            parse_rfc3339_ms("2026-12-17T11:49:07.5+02:00"),
            Some(1_797_500_947_500)
        );
        assert_eq!(
            parse_rfc3339_ms("2026-12-17T07:49:07-02:00"),
            Some(1_797_500_947_000)
        );
    }

    #[test]
    fn rejects_malformed_or_invalid_native_timestamps() {
        for text in [
            "",
            "not-a-time",
            "2026-13-17T09:49:07Z",
            "2026-02-30T09:49:07Z",
            "2026-12-17T25:00:00Z",
            "2026-12-17T09:49:07",
            "2026-12-17T09:49:07.Z",
            "2026-12-17T09:49:07+0200",
        ] {
            assert_eq!(parse_rfc3339_ms(text), None, "{text}");
        }
        let negative = Value::from(-1);
        assert_eq!(ms_value(&negative), None);
        assert_eq!(time_value(&Value::String("nope".into())), None);
    }
}
