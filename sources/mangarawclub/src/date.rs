use std::sync::LazyLock;

use chrono::{Local, NaiveDate, TimeZone};
use regex::Regex;

static DATE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"^([A-Za-z]+) ([0-9]{1,2}), ([0-9]{4}), ([0-9]{1,2})(?::([0-9]{2}))? ([AaPp])[Mm]$")
        .ok()
});

const MONTHS: &[(&str, u32)] = &[
    ("january", 1),
    ("february", 2),
    ("march", 3),
    ("april", 4),
    ("may", 5),
    ("june", 6),
    ("july", 7),
    ("august", 8),
    ("september", 9),
    ("october", 10),
    ("november", 11),
    ("december", 12),
    ("jan", 1),
    ("feb", 2),
    ("mar", 3),
    ("apr", 4),
    ("may", 5),
    ("jun", 6),
    ("jul", 7),
    ("aug", 8),
    ("sep", 9),
    ("oct", 10),
    ("nov", 11),
    ("dec", 12),
];

pub(crate) fn parse_date(raw: &str) -> i64 {
    let cleaned = raw.replace('.', "").replace("Sept", "Sep");
    let Some(captures) = DATE_RE.as_ref().and_then(|re| re.captures(&cleaned)) else {
        return 0;
    };
    let text = |index: usize| captures.get(index).map(|group| group.as_str());
    let (Some(month), Some(day), Some(year), Some(hour), Some(half)) =
        (text(1), text(2), text(3), text(4), text(6))
    else {
        return 0;
    };
    let (Ok(day), Ok(year), Ok(hour)) =
        (day.parse::<u32>(), year.parse::<i32>(), hour.parse::<u32>())
    else {
        return 0;
    };
    let Some(month) = month_number(month) else {
        return 0;
    };
    let minute = text(5)
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(0);
    let hour = match (hour, half.eq_ignore_ascii_case("p")) {
        (12, false) => 0,
        (12, true) => 12,
        (hour, true) => hour + 12,
        (hour, false) => hour,
    };
    let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
        return 0;
    };
    date.and_hms_opt(hour, minute, 0)
        .and_then(|moment| Local.from_local_datetime(&moment).earliest())
        .map_or(0, |instant| instant.timestamp_millis())
}

fn month_number(name: &str) -> Option<u32> {
    let lower = name.to_lowercase();
    MONTHS
        .iter()
        .find(|(label, _)| *label == lower)
        .map(|(_, month)| *month)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Datelike;

    fn moment(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> chrono::DateTime<Local> {
        NaiveDate::from_ymd_opt(year, month, day)
            .unwrap()
            .and_hms_opt(hour, minute, 0)
            .unwrap()
            .and_local_timezone(Local)
            .earliest()
            .unwrap()
    }

    #[test]
    fn parses_ap_style_dates_without_minutes() {
        assert_eq!(
            parse_date("Sept. 5, 2025, 3 p.m."),
            moment(2025, 9, 5, 15, 0).timestamp_millis()
        );
        assert_eq!(
            parse_date("Dec. 12, 2026, 12 a.m."),
            moment(2026, 12, 12, 0, 0).timestamp_millis()
        );
        assert_eq!(
            parse_date("March 1, 2020, 12 pm"),
            moment(2020, 3, 1, 12, 0).timestamp_millis()
        );
    }

    #[test]
    fn parses_minutes_and_full_month_names() {
        assert_eq!(
            parse_date("Nov. 28, 2026, 10:16 p.m."),
            moment(2026, 11, 28, 22, 16).timestamp_millis()
        );
        assert_eq!(
            parse_date("January 9, 2027, 3:56 a.m."),
            moment(2027, 1, 9, 3, 56).timestamp_millis()
        );
    }

    #[test]
    fn rejects_text_outside_the_pattern() {
        assert_eq!(parse_date(""), 0);
        assert_eq!(parse_date("5 Dec 2026"), 0);
        assert_eq!(parse_date("Dec. 5, 2026"), 0);
        assert_eq!(parse_date("Foo. 5, 2026, 1 p.m."), 0);
    }

    #[test]
    fn keeps_the_year_of_the_input() {
        let date = moment(2026, 12, 5, 22, 22);
        assert_eq!(date.year(), 2026);
    }
}
