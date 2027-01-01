use chrono::DateTime;

pub(crate) fn parse_instant(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    DateTime::parse_from_rfc3339(raw.trim()).map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::parse_instant;

    #[test]
    fn reads_an_iso_instant() {
        assert_eq!(
            parse_instant(Some("2024-10-19T23:00:00.000000Z")),
            1_729_378_800_000
        );
        assert_eq!(
            parse_instant(Some("2022-02-10T18:49:59+00:00")),
            1_644_518_999_000
        );
        assert_eq!(parse_instant(None), 0);
        assert_eq!(parse_instant(Some("20/10/2024")), 0);
    }
}
