use std::sync::LazyLock;

use chrono::{Local, NaiveDate, TimeZone};
use regex::Regex;

static CHAPTER_DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([0-9]{1,2}) ([A-Za-z]+)\. ([0-9]{4})$").ok());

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

pub(crate) fn parse_chapter_date(text: &str) -> i64 {
    let Some(captures) = CHAPTER_DATE_RE
        .as_ref()
        .and_then(|re| re.captures(text.trim()))
    else {
        return 0;
    };
    let (Some(day), Some(month), Some(year)) = (captures.get(1), captures.get(2), captures.get(3))
    else {
        return 0;
    };
    let Ok(day) = day.as_str().parse::<u32>() else {
        return 0;
    };
    let Ok(year) = year.as_str().parse::<i32>() else {
        return 0;
    };
    let Some(month) = month_number(month.as_str()) else {
        return 0;
    };
    let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|midnight| Local.from_local_datetime(&midnight).earliest())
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

    #[test]
    fn parses_the_short_english_pattern() {
        let date = NaiveDate::from_ymd_opt(2018, 9, 6).unwrap();
        let expected = date
            .and_hms_opt(0, 0, 0)
            .and_then(|midnight| Local.from_local_datetime(&midnight).earliest())
            .unwrap()
            .timestamp_millis();
        assert_eq!(parse_chapter_date("06 Sep. 2018"), expected);
        assert_eq!(parse_chapter_date("6 sep. 2018"), expected);
    }

    #[test]
    fn rejects_text_outside_the_pattern() {
        assert_eq!(parse_chapter_date("2018-09-06"), 0);
        assert_eq!(parse_chapter_date("06 Sep 2018"), 0);
        assert_eq!(parse_chapter_date(""), 0);
    }
}
