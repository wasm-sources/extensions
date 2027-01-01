use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, TimeZone, Weekday};

const SYSTEM_OFFSET_SECONDS: i32 = 7 * 3600;

fn zone() -> Option<FixedOffset> {
    FixedOffset::east_opt(SYSTEM_OFFSET_SECONDS)
}

fn start_of_day_millis(date: NaiveDate) -> i64 {
    let Some(zone) = zone() else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| zone.from_local_datetime(&naive).single())
        .map_or(0, |value| value.timestamp_millis())
}

pub(crate) fn parse_long_date(text: &str) -> i64 {
    NaiveDate::parse_from_str(text, "%B %d, %Y")
        .or_else(|_| NaiveDate::parse_from_str(text, "%b %d, %Y"))
        .map_or(0, start_of_day_millis)
}

pub(crate) fn parse_short_date(text: &str) -> i64 {
    let mut parts = text.split('-');
    let (Some(month), Some(day), Some(year), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return 0;
    };
    let (Ok(month), Ok(day), Ok(year)) = (
        month.parse::<u32>(),
        day.parse::<u32>(),
        year.parse::<i32>(),
    ) else {
        return 0;
    };
    NaiveDate::from_ymd_opt(2000 + year, month, day).map_or(0, start_of_day_millis)
}

pub(crate) fn weekday_name(now_ms: i64) -> Option<&'static str> {
    let zone = zone()?;
    let local = DateTime::from_timestamp_millis(now_ms)?.with_timezone(&zone);
    Some(match local.weekday() {
        Weekday::Mon => "monday",
        Weekday::Tue => "tuesday",
        Weekday::Wed => "wednesday",
        Weekday::Thu => "thursday",
        Weekday::Fri => "friday",
        Weekday::Sat => "saturday",
        Weekday::Sun => "sunday",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_dates_accept_full_and_short_month_names() {
        let full = parse_long_date("November 27, 2026");
        assert_eq!(full, parse_long_date("Nov 27, 2026"));
        assert_eq!(full, 1_795_712_400_000);
    }

    #[test]
    fn long_dates_reject_other_shapes() {
        assert_eq!(parse_long_date("27 November 2026"), 0);
        assert_eq!(parse_long_date(""), 0);
    }

    #[test]
    fn short_dates_are_month_day_two_digit_year() {
        assert_eq!(
            parse_short_date("1-5-26"),
            parse_long_date("January 5, 2026")
        );
        assert_eq!(parse_short_date("13-5-26"), 0);
        assert_eq!(parse_short_date("1-5"), 0);
    }

    #[test]
    fn weekday_follows_the_system_offset() {
        assert_eq!(weekday_name(1_795_712_400_000), Some("friday"));
    }
}
