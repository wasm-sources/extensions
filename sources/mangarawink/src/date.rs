use std::sync::LazyLock;

use chrono::{Months, TimeZone, Utc};
use regex::Regex;

static RELATIVE_DATE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"([0-9]+)[ \t]*(秒|分|時間|日|週間|月|年)前").ok());

#[derive(Clone, Copy)]
enum Unit {
    Seconds,
    Minutes,
    Hours,
    Days,
    Weeks,
    Months,
    Years,
}

fn unit_of(text: &str) -> Option<Unit> {
    match text {
        "秒" => Some(Unit::Seconds),
        "分" => Some(Unit::Minutes),
        "時間" => Some(Unit::Hours),
        "日" => Some(Unit::Days),
        "週間" => Some(Unit::Weeks),
        "月" => Some(Unit::Months),
        "年" => Some(Unit::Years),
        _ => None,
    }
}

pub(crate) fn parse_relative_date(text: Option<&str>, now: i64) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    let Some(regex) = RELATIVE_DATE.as_ref() else {
        return 0;
    };
    let Some(captures) = regex.captures(text) else {
        return 0;
    };
    let Some(amount) = captures.get(1).and_then(|m| m.as_str().parse::<i64>().ok()) else {
        return 0;
    };
    let Some(unit) = captures.get(2).and_then(|m| unit_of(m.as_str())) else {
        return 0;
    };
    subtract(now, amount, unit)
}

fn subtract(now: i64, amount: i64, unit: Unit) -> i64 {
    let seconds = match unit {
        Unit::Seconds => Some(amount),
        Unit::Minutes => amount.checked_mul(60),
        Unit::Hours => amount.checked_mul(3_600),
        Unit::Days => amount.checked_mul(86_400),
        Unit::Weeks => amount.checked_mul(604_800),
        Unit::Months => return subtract_calendar(now, amount, true),
        Unit::Years => return subtract_calendar(now, amount, false),
    };
    seconds
        .and_then(|seconds| now.checked_sub(seconds.checked_mul(1_000)?))
        .unwrap_or(0)
}

fn subtract_calendar(now: i64, amount: i64, months: bool) -> i64 {
    let Ok(amount) = u32::try_from(amount) else {
        return 0;
    };
    let count = if months {
        amount
    } else {
        amount.saturating_mul(12)
    };
    Utc.timestamp_millis_opt(now)
        .single()
        .and_then(|datetime| datetime.checked_sub_months(Months::new(count)))
        .map_or(0, |datetime| datetime.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_562_639_910;

    #[test]
    fn parses_the_japanese_units() {
        assert_eq!(parse_relative_date(Some("3 日前"), NOW), NOW - 259_200_000);
        assert_eq!(
            parse_relative_date(Some("1 週間前"), NOW),
            NOW - 604_800_000
        );
        assert_eq!(parse_relative_date(Some("5 時間前"), NOW), NOW - 18_000_000);
        assert_eq!(parse_relative_date(Some("30 分前"), NOW), NOW - 1_800_000);
        assert_eq!(parse_relative_date(Some("10 秒前"), NOW), NOW - 10_000);
    }

    #[test]
    fn calendar_units_keep_the_time_of_day() {
        assert_eq!(parse_relative_date(Some("1 月前"), NOW), 1_793_970_639_910);
        assert_eq!(parse_relative_date(Some("1 年前"), NOW), 1_765_026_639_910);
    }

    #[test]
    fn missing_or_unknown_is_zero() {
        assert_eq!(parse_relative_date(None, NOW), 0);
        assert_eq!(parse_relative_date(Some(""), NOW), 0);
        assert_eq!(parse_relative_date(Some("昨日"), NOW), 0);
    }
}
