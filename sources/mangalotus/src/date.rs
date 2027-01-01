use chrono::DateTime;

#[must_use]
pub(crate) fn parse_instant(value: Option<&str>) -> i64 {
    let Some(value) = value else {
        return 0;
    };
    DateTime::parse_from_rfc3339(value.trim()).map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_and_malformed_instants_are_zero() {
        assert_eq!(parse_instant(None), 0);
        assert_eq!(parse_instant(Some("")), 0);
        assert_eq!(parse_instant(Some("2026-12-05")), 0);
        assert_eq!(parse_instant(Some("yesterday")), 0);
    }

    #[test]
    fn offsets_decide_the_instant() {
        assert_eq!(
            parse_instant(Some("2026-12-05T13:02:27+00:00")),
            1_796_475_747_000
        );
        assert_eq!(
            parse_instant(Some("2026-12-05T15:02:27+02:00")),
            1_796_475_747_000
        );
        assert_eq!(
            parse_instant(Some("2026-12-05T13:02:27Z")),
            1_796_475_747_000
        );
    }
}
