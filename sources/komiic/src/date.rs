use chrono::DateTime;

pub(crate) fn parse_required(text: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_komiic_timestamps() {
        assert_eq!(
            parse_required("2026-11-30T07:33:58Z"),
            Some(1_796_024_038_000)
        );
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(parse_required("yesterday"), None);
    }
}
