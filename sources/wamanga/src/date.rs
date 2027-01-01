use chrono::DateTime;

pub(crate) fn instant_millis(value: Option<&str>) -> i64 {
    value
        .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
        .map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso_instants() {
        assert_eq!(instant_millis(Some("1970-01-01T00:00:01Z")), 1_000);
        assert_eq!(
            instant_millis(Some("2026-12-04T13:52:38.931Z")),
            1_796_392_358_931
        );
        assert_eq!(
            instant_millis(Some("2026-12-04T14:52:38+01:00")),
            1_796_392_358_000
        );
    }

    #[test]
    fn falls_back_to_zero() {
        assert_eq!(instant_millis(None), 0);
        assert_eq!(instant_millis(Some("not a date")), 0);
    }
}
