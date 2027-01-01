use chrono::DateTime;

pub(crate) fn parse_instant(value: Option<&str>) -> i64 {
    value
        .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso_instants() {
        assert_eq!(
            parse_instant(Some("2026-12-05T17:14:59.358Z")),
            1_796_490_899_358
        );
        assert_eq!(
            parse_instant(Some("2026-12-05T17:14:59Z")),
            1_796_490_899_000
        );
        assert_eq!(
            parse_instant(Some("2026-12-05T19:14:59.358+02:00")),
            1_796_490_899_358
        );
    }

    #[test]
    fn missing_or_invalid_is_zero() {
        assert_eq!(parse_instant(None), 0);
        assert_eq!(parse_instant(Some("")), 0);
        assert_eq!(parse_instant(Some("yesterday")), 0);
    }
}
