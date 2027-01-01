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
    fn parses_offsets_and_fractional_seconds() {
        assert_eq!(
            instant_millis(Some("2026-09-05T23:06:50.712067+03:00")),
            1_788_638_810_712
        );
        assert_eq!(instant_millis(Some("1970-01-01T00:00:00Z")), 0);
        assert_eq!(instant_millis(Some("bogus")), 0);
        assert_eq!(instant_millis(None), 0);
    }
}
