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
    fn parses_millisecond_timestamps() {
        assert_eq!(
            parse_instant(Some("2026-05-04T17:08:05.099Z")),
            1_777_914_485_099
        );
    }

    #[test]
    fn parses_without_fraction() {
        assert_eq!(
            parse_instant(Some("2026-05-04T17:08:05Z")),
            1_777_914_485_000
        );
    }

    #[test]
    fn parses_offsets() {
        assert_eq!(
            parse_instant(Some("2026-05-04T19:08:05.099+02:00")),
            1_777_914_485_099
        );
    }

    #[test]
    fn missing_or_invalid_is_zero() {
        assert_eq!(parse_instant(None), 0);
        assert_eq!(parse_instant(Some("")), 0);
        assert_eq!(parse_instant(Some("2026-05-04")), 0);
        assert_eq!(parse_instant(Some("not a date")), 0);
    }
}
