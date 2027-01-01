use chrono::{Local, NaiveDateTime, TimeZone};

const PATTERN: &str = "%Y-%m-%d %H:%M:%S";

pub(crate) fn parse_datetime(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    let Ok(naive) = NaiveDateTime::parse_from_str(raw, PATTERN) else {
        return 0;
    };
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map_or(0, |moment| moment.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_site_datetime_format() {
        let parsed = parse_datetime(Some("2025-10-14 06:15:01"));
        let expected = Local
            .with_ymd_and_hms(2025, 10, 14, 6, 15, 1)
            .earliest()
            .map(|moment| moment.timestamp_millis());
        assert_eq!(Some(parsed), expected);
    }

    #[test]
    fn missing_or_invalid_dates_are_zero() {
        assert_eq!(parse_datetime(None), 0);
        assert_eq!(parse_datetime(Some("14/10/2025")), 0);
        assert_eq!(parse_datetime(Some("")), 0);
    }
}
