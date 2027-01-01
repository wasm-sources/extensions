pub(crate) fn parse_instant(text: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(text).map_or(0, |instant| instant.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso_instants_with_and_without_fraction() {
        assert_eq!(
            parse_instant("2026-11-17T21:48:10.000000Z"),
            1_794_952_090_000
        );
        assert_eq!(parse_instant("2026-11-17T21:48:10Z"), 1_794_952_090_000);
        assert_eq!(
            parse_instant("2026-11-17T23:48:10+02:00"),
            1_794_952_090_000
        );
    }

    #[test]
    fn unparsable_instants_become_zero() {
        assert_eq!(parse_instant(""), 0);
        assert_eq!(parse_instant("yesterday"), 0);
    }
}
