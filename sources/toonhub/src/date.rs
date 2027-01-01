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
            parse_instant(Some("2026-09-09T16:56:15.069Z")),
            1_788_972_975_069
        );
        assert_eq!(
            parse_instant(Some("2026-09-09T16:56:15Z")),
            1_788_972_975_000
        );
    }

    #[test]
    fn missing_or_invalid_is_zero() {
        assert_eq!(parse_instant(None), 0);
        assert_eq!(parse_instant(Some("")), 0);
        assert_eq!(parse_instant(Some("soon")), 0);
    }
}
