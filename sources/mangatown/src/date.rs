use std::sync::LazyLock;

use chrono::{Duration, Local, NaiveDate, TimeZone};
use regex::Regex;

static DATE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)\.? ([0-9]{1,2}), ?([0-9]{4})$",
    )
    .ok()
});

const MONTHS: &[(&str, u32)] = &[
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

pub(crate) fn parse_date(text: &str, now_millis: i64) -> i64 {
    if text.contains("Today") {
        return now_millis;
    }
    if text.contains("Yesterday") {
        return yesterday(now_millis);
    }
    let Some(captures) = DATE_RE.as_ref().and_then(|re| re.captures(text.trim())) else {
        return 0;
    };
    let text_of = |index: usize| captures.get(index).map(|group| group.as_str());
    let (Some(month), Some(day), Some(year)) = (text_of(1), text_of(2), text_of(3)) else {
        return 0;
    };
    let (Ok(day), Ok(year)) = (day.parse::<u32>(), year.parse::<i32>()) else {
        return 0;
    };
    let Some(month) = month_number(month) else {
        return 0;
    };
    let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|midnight| Local.from_local_datetime(&midnight).earliest())
        .map_or(0, |instant| instant.timestamp_millis())
}

fn yesterday(now_millis: i64) -> i64 {
    let Some(now) = Local.timestamp_millis_opt(now_millis).single() else {
        return 0;
    };
    (now - Duration::days(1)).timestamp_millis()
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

    fn fixed(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> i64 {
        NaiveDate::from_ymd_opt(year, month, day)
            .unwrap()
            .and_hms_opt(hour, minute, 0)
            .unwrap()
            .and_local_timezone(Local)
            .earliest()
            .unwrap()
            .timestamp_millis()
    }

    #[test]
    fn parses_the_mangatown_date_pattern() {
        assert_eq!(parse_date("Nov 28,2026", 0), fixed(2026, 11, 28, 0, 0));
        assert_eq!(parse_date("Dec 6, 2026", 0), fixed(2026, 12, 6, 0, 0));
        assert_eq!(parse_date("Jan 1,2020", 0), fixed(2020, 1, 1, 0, 0));
        assert_eq!(parse_date("nonsense", 0), 0);
    }

    #[test]
    fn keeps_the_clock_for_today_and_yesterday() {
        let now = fixed(2026, 12, 6, 21, 46);
        assert_eq!(parse_date("Today Dec 06,2026", now), now);
        assert_eq!(
            parse_date("Yesterday Dec 05,2026", now),
            fixed(2026, 12, 5, 21, 46)
        );
    }
}
