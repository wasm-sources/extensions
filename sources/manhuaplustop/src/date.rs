use std::sync::LazyLock;

use chrono::{DateTime, Datelike, Duration, Months, TimeZone, Utc};
use regex::Regex;

static RELATIVE_DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(\d+)([smhdwMy]) ago\z").ok());

pub(crate) fn parse_relative_date(date: &str, now_ms: i64) -> i64 {
    let Some(regex) = RELATIVE_DATE_RE.as_ref() else {
        return 0;
    };
    let Some(captures) = regex.captures(date) else {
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
    match captures.get(2).map(|group| group.as_str()) {
        Some("s") => subtract(now, Duration::try_seconds(amount)),
        Some("m") => subtract(now, Duration::try_minutes(amount)),
        Some("h") => subtract(now, Duration::try_hours(amount)),
        Some("d") => subtract(now, Duration::try_days(amount)),
        Some("w") => subtract(now, Duration::try_weeks(amount)),
        Some("M") => subtract_months(now, amount),
        Some("y") => subtract_years(now, amount),
        _ => 0,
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

    const NOW: i64 = 1_796_573_024_542;

    #[test]
    fn parses_each_unit() {
        assert_eq!(parse_relative_date("15h ago", NOW), NOW - 54_000_000);
        assert_eq!(parse_relative_date("3d ago", NOW), NOW - 259_200_000);
        assert_eq!(parse_relative_date("2w ago", NOW), NOW - 1_209_600_000);
    }

    #[test]
    fn months_and_years_follow_the_calendar() {
        assert_eq!(parse_relative_date("1M ago", NOW), 1_793_981_024_542);
        assert_eq!(parse_relative_date("1y ago", NOW), 1_765_037_024_542);
        assert_eq!(parse_relative_date("3y ago", NOW), 1_701_878_624_542);
    }

    #[test]
    fn rejects_other_shapes() {
        assert_eq!(parse_relative_date("yesterday", NOW), 0);
        assert_eq!(parse_relative_date("15h", NOW), 0);
        assert_eq!(parse_relative_date("15x ago", NOW), 0);
    }
}
