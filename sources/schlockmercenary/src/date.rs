use chrono::{Local, NaiveDate, TimeZone};

pub(crate) fn parse_day(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()
}

pub(crate) fn start_of_day(date: NaiveDate) -> i64 {
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |dt| dt.timestamp_millis())
}

pub(crate) fn parse_last_day(url: &str) -> Option<NaiveDate> {
    let chars: Vec<char> = url.chars().collect();
    let text: String = chars.iter().skip(chars.len().saturating_sub(10)).collect();
    parse_day(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_date_from_the_end_of_the_url() {
        assert_eq!(
            parse_last_day("/2001-10-01"),
            NaiveDate::from_ymd_opt(2001, 10, 1)
        );
        assert_eq!(
            parse_last_day("https://www.schlockmercenary.com/2001-11-11"),
            NaiveDate::from_ymd_opt(2001, 11, 11)
        );
        assert_eq!(parse_last_day("/short"), None);
    }

    #[test]
    fn days_parse_to_midnight() {
        let date = parse_day("2001-10-01").expect("date");
        let midnight = start_of_day(date);
        assert_ne!(midnight, 0);
        assert_eq!(
            start_of_day(date + chrono::Duration::days(1)) - midnight,
            86_400_000
        );
    }
}
