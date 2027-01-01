use chrono::DateTime;

pub(crate) fn parse_instant(raw: Option<&str>) -> i64 {
    let Some(text) = raw.map(str::trim) else {
        return 0;
    };
    DateTime::parse_from_rfc3339(text).map_or(0, |datetime| datetime.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_an_iso_instant() {
        assert_eq!(
            parse_instant(Some("2020-06-09T21:42:36+00:00")),
            1_591_738_956_000
        );
        assert_eq!(
            parse_instant(Some("2020-06-09T21:42:36Z")),
            1_591_738_956_000
        );
    }

    #[test]
    fn returns_zero_for_missing_or_invalid_instants() {
        assert_eq!(parse_instant(None), 0);
        assert_eq!(parse_instant(Some("yesterday")), 0);
    }
}
