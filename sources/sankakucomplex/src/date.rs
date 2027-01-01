use chrono::{FixedOffset, NaiveDateTime, TimeZone};

const API_OFFSET_SECONDS: i32 = -10 * 60 * 60;
const DATE_FORMAT: &str = "%Y-%m-%d %H:%M";

pub(crate) fn parse_pool_date(text: &str) -> i64 {
    let offset = FixedOffset::east_opt(API_OFFSET_SECONDS);
    let parsed = NaiveDateTime::parse_from_str(text, DATE_FORMAT);
    match (offset, parsed) {
        (Some(offset), Ok(date)) => offset
            .from_local_datetime(&date)
            .single()
            .map_or(0, |date| date.timestamp_millis()),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::parse_pool_date;

    #[test]
    fn parses_at_ten_hours_behind_utc() {
        assert_eq!(parse_pool_date("2026-10-10 12:17"), 1_791_670_620_000);
    }

    #[test]
    fn unparsable_dates_are_zero() {
        assert_eq!(parse_pool_date("2026-10-10"), 0);
        assert_eq!(parse_pool_date("not a date"), 0);
    }
}
