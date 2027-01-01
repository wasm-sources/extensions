use chrono::DateTime;

pub(crate) fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |dt| dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instants_parse_with_offsets() {
        assert_eq!(
            parse_instant(Some("2026-12-06T19:55:39.467Z")),
            1_796_586_939_467
        );
        assert_eq!(
            parse_instant(Some("2026-12-06T22:55:39.467+03:00")),
            1_796_586_939_467
        );
    }

    #[test]
    fn missing_or_broken_instants_are_zero() {
        assert_eq!(parse_instant(None), 0);
        assert_eq!(parse_instant(Some("")), 0);
        assert_eq!(parse_instant(Some("later")), 0);
    }
}
