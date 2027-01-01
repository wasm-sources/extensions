pub(crate) fn parse_local_date_time(text: &str) -> i64 {
    chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f")
        .map_or(0, |date| date.and_utc().timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_local_date_times_as_utc() {
        assert_eq!(
            parse_local_date_time("2026-12-04T17:19:23.797000"),
            1_796_404_763_797
        );
        assert_eq!(
            parse_local_date_time("2026-12-04T17:19:23"),
            1_796_404_763_000
        );
    }

    #[test]
    fn unparsable_dates_become_zero() {
        assert_eq!(parse_local_date_time(""), 0);
        assert_eq!(parse_local_date_time("2026-12-04"), 0);
    }
}
