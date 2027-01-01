use chrono::{Local, NaiveDate, TimeZone};

pub(crate) fn parse_date(text: &str) -> i64 {
    NaiveDate::parse_from_str(text.trim(), "%B %d, %Y")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use chrono::{Datelike, Timelike};

    use super::*;

    #[test]
    fn parses_english_month_dates_at_local_midnight() {
        let millis = parse_date("November 23, 2026");
        let parsed = Local
            .timestamp_millis_opt(millis)
            .single()
            .map(|date| (date.year(), date.month(), date.day(), date.hour()));
        assert_eq!(parsed, Some((2026, 11, 23, 0)));
    }

    #[test]
    fn rejects_unknown_dates() {
        assert_eq!(parse_date(""), 0);
        assert_eq!(parse_date("23/11/2026"), 0);
    }
}
