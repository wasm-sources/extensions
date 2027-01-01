use chrono::DateTime;

pub(crate) fn instant_millis(value: Option<&str>) -> i64 {
    value
        .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
        .map_or(0, |instant| instant.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso_instants() {
        assert_eq!(instant_millis(Some("1970-01-01T00:00:00Z")), 0);
        assert_eq!(instant_millis(Some("1970-01-01T00:00:01.250Z")), 1_250);
        assert_eq!(
            instant_millis(Some("1970-01-01T01:00:00+01:00")),
            0,
            "offsets resolve to the same instant"
        );
        assert_eq!(instant_millis(Some("1970-01-02T00:00:00Z")), 86_400_000);
    }

    #[test]
    fn missing_or_invalid_dates_are_zero() {
        assert_eq!(instant_millis(None), 0);
        assert_eq!(instant_millis(Some("")), 0);
        assert_eq!(instant_millis(Some("2026-11-28")), 0);
    }
}
