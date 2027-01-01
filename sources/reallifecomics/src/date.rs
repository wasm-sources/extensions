use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone};

pub(crate) fn local_datetime(ms: i64) -> Option<DateTime<Local>> {
    DateTime::from_timestamp_millis(ms).map(|utc| utc.with_timezone(&Local))
}

pub(crate) fn year_of(ms: i64) -> i32 {
    local_datetime(ms).map_or(1970, |dt| dt.year())
}

pub(crate) fn parse_start_of_day(text: &str, format: &str) -> i64 {
    NaiveDate::parse_from_str(text, format)
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |dt| dt.timestamp_millis())
}

pub(crate) fn format_local(ms: i64, format: &str) -> Option<String> {
    local_datetime(ms).map(|dt| dt.format(format).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_calendar_month_and_day() {
        assert_eq!(
            NaiveDate::parse_from_str("January 2026 5", "%B %Y %d").ok(),
            NaiveDate::from_ymd_opt(2026, 1, 5)
        );
        assert_eq!(
            NaiveDate::parse_from_str("December 1999 31", "%B %Y %d").ok(),
            NaiveDate::from_ymd_opt(1999, 12, 31)
        );
    }

    #[test]
    fn rejects_text_without_a_date() {
        assert_eq!(parse_start_of_day("January 2026", "%B %Y %d"), 0);
        assert_eq!(parse_start_of_day("", "%B %Y %d"), 0);
    }

    #[test]
    fn formats_a_chapter_name() {
        let date = NaiveDate::from_ymd_opt(2026, 1, 5)
            .and_then(|date| date.and_hms_opt(0, 0, 0))
            .and_then(|naive| Local.from_local_datetime(&naive).earliest());
        let date = date.expect("local midnight");
        assert_eq!(
            format_local(date.timestamp_millis(), "%A, %b %d, %Y").as_deref(),
            Some("Monday, Jan 05, 2026")
        );
    }

    #[test]
    fn reads_the_year_from_the_clock() {
        let january_first_2027 = NaiveDate::from_ymd_opt(2027, 1, 1)
            .and_then(|date| date.and_hms_opt(0, 0, 10))
            .and_then(|naive| Local.from_local_datetime(&naive).earliest())
            .expect("local time");
        assert_eq!(year_of(january_first_2027.timestamp_millis()), 2027);
    }
}
