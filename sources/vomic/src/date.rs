use chrono::{FixedOffset, NaiveDateTime, TimeZone};

const SHANGHAI_OFFSET_SECONDS: i32 = 8 * 3600;

pub(crate) fn parse_date_time(value: Option<&str>) -> i64 {
    let Some(value) = value else {
        return 0;
    };
    let Ok(naive) = NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(SHANGHAI_OFFSET_SECONDS) else {
        return 0;
    };
    offset
        .from_local_datetime(&naive)
        .earliest()
        .map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dates_in_the_shanghai_zone() {
        assert_eq!(
            parse_date_time(Some("2026-11-22 17:31:15")),
            1_795_339_875_000
        );
        assert_eq!(
            parse_date_time(Some("2026-11-16 23:00:00")),
            1_794_841_200_000
        );
    }

    #[test]
    fn missing_dates_are_zero() {
        assert_eq!(parse_date_time(None), 0);
        assert_eq!(parse_date_time(Some("not a date")), 0);
    }
}
