pub(crate) fn parse_instant(raw: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(raw).map_or(0, |moment| moment.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instants_keep_their_milliseconds() {
        assert_eq!(parse_instant("2026-10-15T22:00:08.240Z"), 1_792_101_608_240);
    }

    #[test]
    fn invalid_instants_are_zero() {
        assert_eq!(parse_instant("2026-10-15"), 0);
        assert_eq!(parse_instant(""), 0);
    }
}
