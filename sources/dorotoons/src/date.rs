use std::sync::LazyLock;

use chrono::{DateTime, Days, Local, Months, TimeZone};
use regex::Regex;

static RELATIVE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(\d+)(mo|m|h|d|w|y) ago$").ok());

pub(crate) fn parse_relative(text: Option<&str>, now_ms: i64) -> i64 {
    let Some(text) = text.map(str::trim) else {
        return 0;
    };
    let Some(captures) = RELATIVE_RE.as_ref().and_then(|regex| regex.captures(text)) else {
        return 0;
    };
    let Some(amount) = captures
        .get(1)
        .and_then(|group| group.as_str().parse::<i64>().ok())
    else {
        return 0;
    };
    let unit = captures.get(2).map_or("y", |group| group.as_str());
    let Some(now) = Local.timestamp_millis_opt(now_ms).earliest() else {
        return 0;
    };
    let shifted = match unit {
        "m" => now.checked_sub_signed(chrono::Duration::minutes(amount)),
        "h" => now.checked_sub_signed(chrono::Duration::hours(amount)),
        "d" => subtract_days(now, amount),
        "w" => subtract_days(now, amount.saturating_mul(7)),
        "mo" => now.checked_sub_months(Months::new(u32::try_from(amount).unwrap_or(u32::MAX))),
        _ => now.checked_sub_months(Months::new(
            u32::try_from(amount.saturating_mul(12)).unwrap_or(u32::MAX),
        )),
    };
    shifted.map_or(0, |date: DateTime<Local>| date.timestamp_millis())
}

fn subtract_days(now: DateTime<Local>, days: i64) -> Option<DateTime<Local>> {
    let days = u64::try_from(days).ok()?;
    now.checked_sub_days(Days::new(days))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_609_130_000;

    #[test]
    fn subtracts_minutes_hours_and_days() {
        assert_eq!(parse_relative(Some("5m ago"), NOW), NOW - 300_000);
        assert_eq!(parse_relative(Some("3h ago"), NOW), NOW - 3 * 3_600_000);
        assert_eq!(parse_relative(Some("12d ago"), NOW), NOW - 12 * 86_400_000);
        assert_eq!(parse_relative(Some("2w ago"), NOW), NOW - 14 * 86_400_000);
    }

    #[test]
    fn month_units_do_not_fall_through_to_minutes() {
        let two_months = parse_relative(Some("2mo ago"), NOW);
        assert!(two_months < NOW - 50 * 86_400_000);
    }

    #[test]
    fn rejects_values_that_do_not_match_the_whole_pattern() {
        assert_eq!(parse_relative(Some("2 days ago"), NOW), 0);
        assert_eq!(parse_relative(Some("soon"), NOW), 0);
        assert_eq!(parse_relative(None, NOW), 0);
    }
}
