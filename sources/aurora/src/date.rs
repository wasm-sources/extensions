use chrono::{Local, NaiveDate, TimeZone};

pub(crate) fn parse_start_of_day(text: &str, format: &str) -> i64 {
    NaiveDate::parse_from_str(text, format)
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |dt| dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_us_date_format() {
        assert_eq!(
            NaiveDate::parse_from_str("April 10, 2019", "%B %d, %Y").ok(),
            NaiveDate::from_ymd_opt(2019, 4, 10)
        );
        assert_eq!(
            NaiveDate::parse_from_str("May 18, 2019", "%B %d, %Y").ok(),
            NaiveDate::from_ymd_opt(2019, 5, 18)
        );
    }

    #[test]
    fn missing_text_becomes_zero() {
        assert_eq!(parse_start_of_day("", "%B %d, %Y"), 0);
        assert_eq!(parse_start_of_day("Later", "%B %d, %Y"), 0);
    }
}
