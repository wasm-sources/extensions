use std::sync::LazyLock;

use chrono::{Local, TimeZone};
use regex::Regex;

static DATE_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\d{1,2})\s+(\S+)\s+(\d{4})").ok());

const ARABIC_MONTHS: &[(&str, u32)] = &[
    ("يناير", 1),
    ("فبراير", 2),
    ("مارس", 3),
    ("أبريل", 4),
    ("ابريل", 4),
    ("مايو", 5),
    ("يونيو", 6),
    ("يوليو", 7),
    ("أغسطس", 8),
    ("اغسطس", 8),
    ("سبتمبر", 9),
    ("أكتوبر", 10),
    ("اكتوبر", 10),
    ("نوفمبر", 11),
    ("ديسمبر", 12),
];

pub(crate) fn parse_arabic_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    let Some(regex) = DATE_REGEX.as_ref() else {
        return 0;
    };
    let Some(found) = regex.captures(raw) else {
        return 0;
    };
    let Some(day) = found.get(1).and_then(|m| m.as_str().parse::<u32>().ok()) else {
        return 0;
    };
    let month_name = found.get(2).map_or("", |m| m.as_str());
    let Some((_, month)) = ARABIC_MONTHS.iter().find(|(name, _)| *name == month_name) else {
        return 0;
    };
    let Some(year) = found.get(3).and_then(|m| m.as_str().parse::<i32>().ok()) else {
        return 0;
    };
    let Some(naive) = chrono::NaiveDate::from_ymd_opt(year, *month, day)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
    else {
        return 0;
    };
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map_or(0, |moment| moment.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arabic_dates_are_midnight_locally() {
        let expected = Local
            .with_ymd_and_hms(2026, 9, 5, 0, 0, 0)
            .earliest()
            .map(|moment| moment.timestamp_millis());
        assert_eq!(Some(parse_arabic_date(Some("5 سبتمبر 2026"))), expected);
        assert_eq!(
            parse_arabic_date(Some("٥ سبتمبر 2026")),
            0,
            "arabic-indic digits are not in the pattern"
        );
    }

    #[test]
    fn unknown_dates_are_zero() {
        assert_eq!(parse_arabic_date(None), 0);
        assert_eq!(parse_arabic_date(Some("yesterday")), 0);
        assert_eq!(parse_arabic_date(Some("5 September 2026")), 0);
    }
}
