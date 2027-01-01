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
    fn parses_utc_instants() {
        assert_eq!(
            parse_instant(Some("2026-12-06T18:55:43Z")),
            1_796_583_343_000
        );
    }

    #[test]
    fn parses_offsets() {
        assert_eq!(
            parse_instant(Some("2026-12-07T01:54:25+07:00")),
            1_796_583_265_000
        );
    }

    #[test]
    fn missing_and_invalid_values_become_zero() {
        assert_eq!(parse_instant(None), 0);
        assert_eq!(parse_instant(Some("not a date")), 0);
    }
}
