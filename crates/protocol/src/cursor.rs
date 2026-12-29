//! Shared decoding for opaque keyset cursors.

/// Decode one canonical decimal `i64`, matching the representation `Display` produces.
pub(crate) fn decode_canonical_decimal(raw: &str) -> Option<i64> {
    let value = raw.parse::<i64>().ok()?;
    (value.to_string() == raw).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_decimal_accepts_only_display_round_trips() {
        for value in [i64::MIN, -10_000, -1, 0, 1, 10_000, i64::MAX] {
            assert_eq!(decode_canonical_decimal(&value.to_string()), Some(value));
        }
        for malformed in [
            "",
            "-",
            "+1",
            "-0",
            "00",
            "01",
            "-01",
            " 1",
            "1 ",
            "1_0",
            "9223372036854775808",
            "-9223372036854775809",
        ] {
            assert_eq!(decode_canonical_decimal(malformed), None, "{malformed:?}");
        }
    }
}
