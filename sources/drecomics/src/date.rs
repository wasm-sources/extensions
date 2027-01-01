use chrono::DateTime;

pub(crate) fn parse_instant(value: Option<&str>) -> i64 {
    value
        .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
        .map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_japanese_offset() {
        assert_eq!(
            parse_instant(Some("2026-12-04T00:00:00+09:00")),
            1_796_310_000_000
        );
    }

    #[test]
    fn missing_values_become_zero() {
        assert_eq!(parse_instant(None), 0);
        assert_eq!(parse_instant(Some("")), 0);
    }
}
