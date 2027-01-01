use chrono::DateTime;

pub(crate) fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |dt| dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instants_parse_with_microseconds() {
        assert_eq!(
            parse_instant(Some("2026-11-22T14:25:12.000000Z")),
            1_795_357_512_000
        );
    }

    #[test]
    fn missing_or_broken_instants_are_zero() {
        assert_eq!(parse_instant(None), 0);
        assert_eq!(parse_instant(Some("")), 0);
    }
}
