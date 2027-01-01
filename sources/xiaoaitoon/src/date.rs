use chrono::DateTime;

pub(crate) fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|text| DateTime::parse_from_rfc3339(text.trim()).ok())
        .map_or(0, |instant| instant.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso_instants_with_offsets() {
        assert_eq!(
            parse_instant(Some("2026-12-01T01:08:09+00:00")),
            1_796_087_289_000
        );
        assert_eq!(
            parse_instant(Some("2026-12-01T03:08:09+02:00")),
            1_796_087_289_000
        );
    }

    #[test]
    fn returns_zero_for_missing_or_invalid_dates() {
        assert_eq!(parse_instant(None), 0);
        assert_eq!(parse_instant(Some("01.12.26")), 0);
    }
}
