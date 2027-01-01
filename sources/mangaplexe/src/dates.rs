use chrono::NaiveDateTime;

const PATTERN: &str = "%Y-%m-%dT%H:%M:%S";

pub(crate) fn parse_datetime(raw: &str) -> i64 {
    let Ok(naive) = NaiveDateTime::parse_from_str(raw, PATTERN) else {
        return 0;
    };
    naive.and_utc().timestamp_millis()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_site_local_datetime_as_utc() {
        assert_eq!(parse_datetime("2022-07-04T15:47:00"), 1_656_949_620_000);
    }

    #[test]
    fn invalid_dates_are_zero() {
        assert_eq!(parse_datetime("2022-07-04 15:47:00"), 0);
        assert_eq!(parse_datetime(""), 0);
    }
}
