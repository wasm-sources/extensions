use chrono::DateTime;

pub(crate) fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |dt| dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instants_parse_with_fractional_seconds() {
        assert_eq!(
            parse_instant(Some("2025-07-13T15:04:58.000Z")),
            1_752_419_098_000
        );
        assert_eq!(
            parse_instant(Some("2025-07-13T17:04:58+02:00")),
            1_752_419_098_000
        );
    }

    #[test]
    fn missing_or_broken_instants_are_zero() {
        assert_eq!(parse_instant(None), 0);
        assert_eq!(parse_instant(Some("")), 0);
        assert_eq!(parse_instant(Some("hace 2 días")), 0);
    }
}
