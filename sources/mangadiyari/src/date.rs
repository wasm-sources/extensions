pub(crate) fn parse_instant(text: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(text).map_or(0, |instant| instant.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso_instants() {
        assert_eq!(parse_instant("2026-04-26T15:25:02.000Z"), 1_777_217_102_000);
        assert_eq!(parse_instant(""), 0);
    }
}
