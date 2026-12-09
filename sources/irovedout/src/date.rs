use chrono::{Local, NaiveDate, TimeZone};

pub fn parse_date(raw: Option<&str>) -> i64 {
    let Some(text) = raw else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%b %d, %Y") else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |dt| dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_recorded_date_format_at_local_midnight() {
        let first = parse_date(Some("Nov 02, 2018"));
        let second = parse_date(Some("Nov 03, 2018"));
        assert_ne!(first, 0);
        assert_eq!(second - first, 86_400_000);
        assert_eq!(first, parse_date(Some("  Nov 02, 2018  ")));
    }

    #[test]
    fn returns_zero_for_unparseable_dates() {
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("")), 0);
        assert_eq!(parse_date(Some("2 days ago")), 0);
    }
}
