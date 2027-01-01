use chrono::DateTime;

pub(crate) fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|value| DateTime::parse_from_rfc3339(value.trim()).ok())
        .map_or(0, |dt| dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instants_parse_with_their_own_offset() {
        assert_eq!(
            parse_instant(Some("2026-12-04T15:28:43Z")),
            1_796_398_123_000
        );
        assert_eq!(
            parse_instant(Some("2026-12-04T23:28:43+08:00")),
            1_796_398_123_000
        );
    }

    #[test]
    fn missing_or_broken_instants_are_zero() {
        assert_eq!(parse_instant(None), 0);
        assert_eq!(parse_instant(Some("2d ago")), 0);
    }
}
