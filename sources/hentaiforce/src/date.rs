use std::sync::LazyLock;

use chrono::{DateTime, Datelike, Duration, Months, TimeZone, Utc};
use regex::Regex;

static POSTED_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(\d+) (second|minute|hour|day|week|month|year)s? ago\z").ok());

pub(crate) fn parse_posted(posted: Option<&str>, now_ms: i64) -> i64 {
    let Some(text) = posted else {
        return 0;
    };
    let Some(regex) = POSTED_RE.as_ref() else {
        return 0;
    };
    let Some(captures) = regex.captures(text) else {
        return 0;
    };
    let Some(amount) = captures
        .get(1)
        .and_then(|group| group.as_str().parse::<i64>().ok())
    else {
        return 0;
    };
    let Some(now) = Utc.timestamp_millis_opt(now_ms).single() else {
        return 0;
    };
    let unit = captures.get(2).map_or("year", |group| group.as_str());
    match unit {
        "second" => subtract(now, Duration::try_seconds(amount)),
        "minute" => subtract(now, Duration::try_minutes(amount)),
        "hour" => subtract(now, Duration::try_hours(amount)),
        "day" => subtract(now, Duration::try_days(amount)),
        "week" => subtract(now, Duration::try_weeks(amount)),
        "month" => subtract_months(now, amount),
        _ => subtract_years(now, amount),
    }
}

fn subtract(now: DateTime<Utc>, delta: Option<Duration>) -> i64 {
    delta.map_or(0, |delta| {
        now.checked_sub_signed(delta)
            .map_or(0, |instant| instant.timestamp_millis())
    })
}

fn subtract_months(now: DateTime<Utc>, months: i64) -> i64 {
    u32::try_from(months)
        .ok()
        .and_then(|months| now.checked_sub_months(Months::new(months)))
        .map_or(0, |instant| instant.timestamp_millis())
}

fn subtract_years(now: DateTime<Utc>, years: i64) -> i64 {
    let years = i32::try_from(years).unwrap_or(i32::MAX);
    let year = now.year().saturating_sub(years);
    let shifted = now
        .with_year(year)
        .or_else(|| now.with_day(28).and_then(|clamped| clamped.with_year(year)));
    shifted.map_or(0, |instant| instant.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_573_009_627;

    #[test]
    fn parses_every_relative_unit() {
        assert_eq!(parse_posted(Some("15 years ago"), NOW), 1_323_187_409_627);
        assert_eq!(parse_posted(Some("1 day ago"), NOW), NOW - 86_400_000);
        assert_eq!(
            parse_posted(Some("2 weeks ago"), NOW),
            NOW - 14 * 86_400_000
        );
        assert_eq!(parse_posted(Some("3 hours ago"), NOW), NOW - 10_800_000);
        assert_eq!(parse_posted(Some("5 minutes ago"), NOW), NOW - 300_000,);
    }

    #[test]
    fn rejects_anything_but_a_full_match() {
        assert_eq!(parse_posted(None, NOW), 0);
        assert_eq!(parse_posted(Some("15 years"), NOW), 0);
        assert_eq!(parse_posted(Some("posted 15 years ago"), NOW), 0);
        assert_eq!(parse_posted(Some("about 15 years ago"), NOW), 0);
    }

    #[test]
    fn months_and_years_follow_the_calendar() {
        assert_eq!(parse_posted(Some("1 month ago"), NOW), 1_793_981_009_627);
        assert_eq!(parse_posted(Some("1 year ago"), NOW), 1_765_037_009_627);
    }
}
