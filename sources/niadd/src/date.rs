use chrono::{Duration, Local, NaiveDate, TimeZone};
use regex::Regex;
use std::sync::LazyLock;

static NUMBER_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\d+").ok());
static MINUTES_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?i)minut|минут").ok());
static HOURS_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)hour|hora|heure|\bor[ae]\b|stunde|час").ok());

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

pub(crate) fn parse_date(text: Option<&str>, now_ms: i64) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    let amount = NUMBER_RE
        .as_ref()
        .and_then(|regex| regex.find(text))
        .and_then(|found| found.as_str().parse::<i64>().ok());
    let age = amount.and_then(|amount| {
        if MINUTES_RE
            .as_ref()
            .is_some_and(|regex| regex.is_match(text))
        {
            Some(Duration::minutes(amount))
        } else if HOURS_RE.as_ref().is_some_and(|regex| regex.is_match(text)) {
            Some(Duration::hours(amount))
        } else {
            None
        }
    });
    if let Some(age) = age {
        return now_ms.saturating_sub(age.num_milliseconds());
    }
    parse_absolute(text)
}

fn parse_absolute(text: &str) -> i64 {
    let text = text.trim();
    let (month, rest) = text.split_once(' ').unwrap_or((text, ""));
    let Some(month) = MONTHS
        .iter()
        .position(|name| name.eq_ignore_ascii_case(month))
        .and_then(|index| u32::try_from(index + 1).ok())
    else {
        return 0;
    };
    let (day, year) = rest.split_once(',').unwrap_or((rest, ""));
    let (Ok(day), Ok(year)) = (day.trim().parse::<u32>(), year.trim().parse::<i32>()) else {
        return 0;
    };
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use chrono::{Datelike, Timelike};

    use super::*;

    #[test]
    fn parses_english_dates_at_local_midnight() {
        let millis = parse_date(Some("Jul 26, 2025"), 0);
        let parsed = Local
            .timestamp_millis_opt(millis)
            .single()
            .map(|date| (date.year(), date.month(), date.day(), date.hour()));
        assert_eq!(parsed, Some((2025, 7, 26, 0)));
    }

    #[test]
    fn subtracts_relative_ages_from_the_clock() {
        let now = 1_796_594_568_000;
        assert_eq!(
            parse_date(Some("6 minutes ago"), now),
            now - Duration::minutes(6).num_milliseconds()
        );
        assert_eq!(
            parse_date(Some("Il y a 18 heures"), now),
            now - Duration::hours(18).num_milliseconds()
        );
    }

    #[test]
    fn rejects_unknown_text() {
        assert_eq!(parse_date(None, 0), 0);
        assert_eq!(parse_date(Some("something"), 0), 0);
    }
}
