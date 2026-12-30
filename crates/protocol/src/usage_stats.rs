//! Read-only Hub usage and latency aggregation wire types (`hub-api.md#usage-and-latency-statistics`).
//!
//! Every value is derived from existing Task, Round, and claim rows. No counter is stored,
//! and an unknown token observation stays `null` instead of becoming zero.

use serde::{Deserialize, Serialize};

use crate::activity::Usage;
use crate::id::{SpaceId, WorkerId};

/// Query selectors for `GET /v1/stats/usage`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageStatsQuery {
    /// Restrict the Task cohort to one Space.
    pub space_id: Option<SpaceId>,
    /// Absolute lower bound (Unix milliseconds) on Task `createdAtMs`.
    pub since_ms: Option<i64>,
}

/// `GET /v1/stats/usage` response: a read-only usage and latency aggregation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageStatsResponse {
    pub generated_at_ms: i64,
    /// Resolved absolute lower bound on Task `createdAtMs`; `null` when unrestricted.
    pub since_ms: Option<i64>,
    /// Space filter echoed back; `null` when unrestricted.
    pub space_id: Option<SpaceId>,
    pub tasks: UsageTaskCounts,
    pub rounds: UsageRoundAggregate,
    pub tokens: TokenTotals,
    /// Per-Worker breakdown, ordered by `workerId`; only Workers with a claimed Task in
    /// the filtered Task cohort appear.
    pub workers: Vec<WorkerUsage>,
    #[serde(default)]
    pub models: Vec<ModelUsage>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelUsage {
    pub model: Option<String>,
    pub executor_kind: crate::ExecutorKind,
    pub tasks: u64,
    pub settled_rounds: u64,
    pub median_duration_ms: Option<u64>,
    pub tokens: TokenTotals,
}

/// Task counts in the filtered cohort.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageTaskCounts {
    /// Tasks in the cohort, in any status.
    pub total: u64,
    pub finished: u64,
    pub failed: u64,
    pub cancelled: u64,
}

/// Round count and settled-Round duration percentiles.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageRoundAggregate {
    /// All Rounds belonging to the filtered Tasks, open or settled.
    pub total: u64,
    pub duration_ms: RoundDurationPercentiles,
    /// Summed observed completed tool-call duration across settled Rounds that reported
    /// tool metrics; `null` when none did.
    pub tool_duration_ms: Option<u64>,
    /// Summed completed tool-call count across Rounds that reported tool metrics; `null`
    /// when none did.
    pub tool_call_count: Option<u64>,
    /// Summed completed tool-call error count across Rounds that reported tool metrics;
    /// `null` when none did.
    pub tool_error_count: Option<u64>,
    /// `toolDurationMs / summed duration of settled Rounds that reported tool metrics`,
    /// in `0..=1`; `null` when unknown or the denominator is zero.
    pub tool_latency_share: Option<f64>,
    /// `toolErrorCount / toolCallCount`, in `0..=1`; `null` when unknown or the call
    /// count is zero.
    pub tool_error_rate: Option<f64>,
}

/// Nearest-rank percentiles of settled Round durations (`endedAtMs - startedAtMs`),
/// in milliseconds. Each field is `null` when no Round in the cohort is settled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundDurationPercentiles {
    pub median: Option<u64>,
    pub p90: Option<u64>,
    pub max: Option<u64>,
}

/// Summed token observations and the derived cache hit rate.
///
/// Each counter is `null` when no Round in the scope reported it; an observed zero stays
/// zero. `cacheHitRate` is `cacheReadTokens / (inputTokens + cacheReadTokens)`, or `null`
/// when either input counter is unknown or the sum is zero.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenTotals {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub cache_hit_rate: Option<f64>,
}

impl TokenTotals {
    /// Derive totals and the cache hit rate from one accumulated [`Usage`].
    pub fn from_usage(usage: Usage) -> Self {
        let cache_hit_rate = match (usage.input_tokens, usage.cache_read_tokens) {
            (Some(input), Some(cache_read)) => {
                let total = u128::from(input) + u128::from(cache_read);
                (total > 0).then_some(cache_read as f64 / total as f64)
            }
            _ => None,
        };
        Self {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_write_tokens: usage.cache_write_tokens,
            reasoning_tokens: usage.reasoning_tokens,
            cache_hit_rate,
        }
    }
}

/// One Worker's Task and token summary within the filtered Task cohort.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerUsage {
    pub worker_id: WorkerId,
    /// Tasks in the cohort whose claim was committed by this Worker.
    pub tasks: u64,
    pub tokens: TokenTotals,
}

/// Parse a `since` filter as a positive duration (`500ms`, `45s`, `30m`, `24h`, `7d`,
/// `2w`) or an RFC3339 timestamp, returning the absolute Unix-millisecond lower bound.
///
/// A duration is subtracted from `now_ms`; an RFC3339 timestamp is converted directly.
pub fn parse_since(raw: &str, now_ms: i64) -> Result<i64, String> {
    if raw.is_empty() {
        return Err("since must not be empty".to_string());
    }
    let digits_end = raw
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(raw.len());
    if digits_end > 0 && crate::duration_unit_ms(&raw[digits_end..]).is_some() {
        let duration_ms = crate::parse_positive_duration_ms(raw).map_err(|message| {
            if message.contains("positive") {
                "since duration must be positive".to_string()
            } else {
                "since duration is too large".to_string()
            }
        })?;
        return Ok(now_ms.saturating_sub(i64::try_from(duration_ms).unwrap_or(i64::MAX)));
    }
    parse_rfc3339_ms(raw).map_err(|reason| {
        format!("since must be a positive duration such as 24h or an RFC3339 timestamp: {reason}")
    })
}

fn parse_rfc3339_ms(raw: &str) -> Result<i64, &'static str> {
    let bytes = raw.as_bytes();
    if bytes.len() < 20 {
        return Err("timestamp is too short");
    }
    let year = parse_digits(bytes, 0, 4).ok_or("invalid year")?;
    if bytes[4] != b'-' {
        return Err("invalid month separator");
    }
    let month = parse_digits(bytes, 5, 2).ok_or("invalid month")?;
    if bytes[7] != b'-' {
        return Err("invalid day separator");
    }
    let day = parse_digits(bytes, 8, 2).ok_or("invalid day")?;
    if !matches!(bytes[10], b'T' | b't') {
        return Err("date and time must be separated by T");
    }
    let hour = parse_digits(bytes, 11, 2).ok_or("invalid hour")?;
    if bytes[13] != b':' {
        return Err("invalid hour separator");
    }
    let minute = parse_digits(bytes, 14, 2).ok_or("invalid minute")?;
    if bytes[16] != b':' {
        return Err("invalid minute separator");
    }
    let second = parse_digits(bytes, 17, 2).ok_or("invalid second")?;
    let mut index = 19;
    let mut fraction_ms = 0_i64;
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == start {
            return Err("invalid fractional seconds");
        }
        for position in 0..3 {
            let digit = bytes
                .get(start + position)
                .filter(|_| start + position < index)
                .map_or(0, |byte| i64::from(byte - b'0'));
            fraction_ms = fraction_ms * 10 + digit;
        }
    }
    let offset_seconds = match &bytes[index..] {
        [b'Z'] | [b'z'] => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let offset_hour = parse_digits(bytes, index + 1, 2).ok_or("invalid offset hour")?;
            let offset_minute = parse_digits(bytes, index + 4, 2).ok_or("invalid offset minute")?;
            if offset_hour > 23 || offset_minute > 59 {
                return Err("offset is out of range");
            }
            let total = offset_hour * 3_600 + offset_minute * 60;
            if *sign == b'-' {
                -total
            } else {
                total
            }
        }
        _ => return Err("timestamp must end with Z or a +/-HH:MM offset"),
    };
    if !(1..=12).contains(&month) {
        return Err("month is out of range");
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => unreachable!("month was range-checked"),
    };
    if !(1..=days_in_month).contains(&day) {
        return Err("day is out of range");
    }
    if hour > 23 || minute > 59 || second > 59 {
        return Err("time is out of range");
    }
    let days = days_since_epoch(year, month, day);
    let seconds = days
        .checked_mul(86_400)
        .and_then(|value| value.checked_add(hour * 3_600 + minute * 60 + second - offset_seconds))
        .ok_or("timestamp is out of range")?;
    seconds
        .checked_mul(1_000)
        .and_then(|value| value.checked_add(fraction_ms))
        .ok_or("timestamp is out of range")
}

fn parse_digits(bytes: &[u8], start: usize, length: usize) -> Option<i64> {
    let slice = bytes.get(start..start + length)?;
    if !slice.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let mut value = 0_i64;
    for byte in slice {
        value = value * 10 + i64::from(byte - b'0');
    }
    Some(value)
}

/// Days from the Unix epoch to one proleptic Gregorian civil date.
fn days_since_epoch(year: i64, month: i64, day: i64) -> i64 {
    let adjusted_year = if month <= 2 { year - 1 } else { year };
    let era = if adjusted_year >= 0 {
        adjusted_year
    } else {
        adjusted_year - 399
    } / 400;
    let year_of_era = adjusted_year - era * 400;
    let month_prime = (month + 9) % 12;
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    #[test]
    fn durations_are_positive_and_subtract_from_now() {
        assert_eq!(parse_since("500ms", NOW).unwrap(), NOW - 500);
        assert_eq!(parse_since("45s", NOW).unwrap(), NOW - 45_000);
        assert_eq!(parse_since("30m", NOW).unwrap(), NOW - 1_800_000);
        assert_eq!(parse_since("24h", NOW).unwrap(), NOW - 86_400_000);
        assert_eq!(parse_since("7d", NOW).unwrap(), NOW - 604_800_000);
        assert_eq!(parse_since("2w", NOW).unwrap(), NOW - 1_209_600_000);
        assert_eq!(
            parse_since("24h", 1_000).unwrap(),
            1_000 - 86_400_000,
            "a bound before the epoch is still an absolute cutoff"
        );
        for invalid in ["", "0h", "24", "24x", "h", "1.5h", "-24h"] {
            assert!(parse_since(invalid, NOW).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn rfc3339_timestamps_convert_with_offsets_and_fractions() {
        assert_eq!(parse_since("1970-01-01T00:00:00Z", NOW).unwrap(), 0);
        assert_eq!(
            parse_since("2000-01-01T00:00:00Z", NOW).unwrap(),
            946_684_800_000
        );
        assert_eq!(
            parse_since("2000-01-01T01:00:00+01:00", NOW).unwrap(),
            946_684_800_000
        );
        assert_eq!(
            parse_since("1999-12-31T23:30:00-00:30", NOW).unwrap(),
            946_684_800_000
        );
        assert_eq!(
            parse_since("2024-02-29T12:34:56.1239Z", NOW).unwrap(),
            1_709_210_096_123
        );
        for invalid in [
            "2023-02-29T00:00:00Z",
            "2024-13-01T00:00:00Z",
            "2024-01-01 00:00:00Z",
            "2024-01-01T24:00:00Z",
            "2024-01-01T00:00:00",
            "2024-01-01T00:00:00+24:00",
            "2024-01-01T00:00:00.Z",
        ] {
            assert!(parse_since(invalid, NOW).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn token_totals_derive_cache_hit_rate_safely() {
        let totals = TokenTotals::from_usage(Usage {
            input_tokens: Some(250),
            output_tokens: Some(10),
            cache_read_tokens: Some(750),
            cache_write_tokens: Some(0),
            reasoning_tokens: None,
        });
        assert_eq!(totals.cache_hit_rate, Some(0.75));
        assert_eq!(totals.reasoning_tokens, None);

        let zero = TokenTotals::from_usage(Usage {
            input_tokens: Some(0),
            cache_read_tokens: Some(0),
            ..Usage::default()
        });
        assert_eq!(zero.cache_hit_rate, None, "zero denominator stays null");

        let unknown = TokenTotals::from_usage(Usage {
            input_tokens: None,
            cache_read_tokens: Some(10),
            ..Usage::default()
        });
        assert_eq!(unknown.cache_hit_rate, None, "unknown input stays null");
    }

    #[test]
    fn response_json_uses_camel_case_and_null_for_unobserved_totals() {
        let response = UsageStatsResponse {
            generated_at_ms: 100,
            since_ms: None,
            space_id: None,
            tasks: UsageTaskCounts::default(),
            rounds: UsageRoundAggregate::default(),
            tokens: TokenTotals::default(),
            workers: Vec::new(),
            models: Vec::new(),
        };
        let value = serde_json::to_value(&response).unwrap();
        assert_eq!(value["generatedAtMs"], 100);
        assert_eq!(value["sinceMs"], serde_json::Value::Null);
        assert_eq!(value["spaceId"], serde_json::Value::Null);
        assert_eq!(value["tasks"]["finished"], 0);
        assert_eq!(
            value["rounds"]["durationMs"]["median"],
            serde_json::Value::Null
        );
        assert_eq!(value["rounds"]["toolDurationMs"], serde_json::Value::Null);
        assert_eq!(value["rounds"]["toolLatencyShare"], serde_json::Value::Null);
        assert_eq!(value["rounds"]["toolErrorRate"], serde_json::Value::Null);
        assert_eq!(value["tokens"]["cacheHitRate"], serde_json::Value::Null);
        assert!(value["tokens"].get("inputTokens").is_some());
        assert_eq!(value["workers"], serde_json::json!([]));
        let mut legacy = value;
        assert_eq!(
            legacy.as_object_mut().unwrap().remove("models"),
            Some(serde_json::json!([]))
        );
        assert_eq!(
            serde_json::from_value::<UsageStatsResponse>(legacy).unwrap(),
            response
        );
    }
}
