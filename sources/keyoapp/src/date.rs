use std::sync::LazyLock;

use chrono::{Duration, Local, Months, NaiveDate, TimeZone, Timelike, Utc};
use regex::Regex;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

static RELATIVE_DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(a|one|[0-9]+)\s*(\w+)\s+ago").ok());

pub(crate) fn parse_date(raw: &str, now_ms: i64) -> i64 {
    if raw.contains("ago") {
        parse_relative_date(raw, now_ms)
    } else {
        parse_absolute_date(raw)
    }
}

fn parse_absolute_date(raw: &str) -> i64 {
    parse_mmm_d_yyyy(raw)
        .and_then(|(year, month, day)| NaiveDate::from_ymd_opt(year, month, day))
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |dt| dt.timestamp_millis())
}

fn parse_mmm_d_yyyy(text: &str) -> Option<(i32, u32, u32)> {
    let mut parts = text.split(' ');
    let month_str = parts.next()?;
    let day_comma = parts.next()?;
    let year_str = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let month = MONTHS
        .iter()
        .position(|&m| m == month_str)
        .and_then(|idx| u32::try_from(idx + 1).ok())?;
    let day_str = day_comma.strip_suffix(',')?;
    if day_str.is_empty() || day_str.len() > 2 || !day_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let day: u32 = day_str.parse().ok()?;
    if year_str.len() != 4 || !year_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let year: i32 = year_str.parse().ok()?;
    Some((year, month, day))
}

fn parse_relative_date(raw: &str, now_ms: i64) -> i64 {
    let Some(utc) = Utc.timestamp_millis_opt(now_ms).single() else {
        return 0;
    };
    let local = utc.with_timezone(&Local);
    let Some(now) = local.with_second(0).and_then(|dt| dt.with_nanosecond(0)) else {
        return 0;
    };
    let Some(captures) = RELATIVE_DATE_RE.as_ref().and_then(|re| re.captures(raw)) else {
        return 0;
    };
    let amount: i64 = match captures.get(1).map(|m| m.as_str()) {
        Some("a" | "one") => 1,
        Some(digits) => match digits.parse() {
            Ok(value) => value,
            Err(_) => return 0,
        },
        None => return 0,
    };
    let unit = captures.get(2).map_or("", |m| m.as_str());
    let adjusted = match unit {
        "m" | "min" | "mins" | "minute" | "minutes" => Some(now - Duration::minutes(amount)),
        "h" | "hr" | "hrs" | "hour" | "hours" => Some(now - Duration::hours(amount)),
        "d" | "day" | "days" => Some(now - Duration::days(amount)),
        "w" | "wk" | "wks" | "week" | "weeks" => Some(now - Duration::weeks(amount)),
        "mo" | "mos" | "month" | "months" => u32::try_from(amount)
            .ok()
            .and_then(|m| now.checked_sub_months(Months::new(m))),
        "y" | "yr" | "yrs" | "year" | "years" => u32::try_from(amount)
            .ok()
            .and_then(|y| y.checked_mul(12))
            .and_then(|m| now.checked_sub_months(Months::new(m))),
        _ => Some(now),
    };
    adjusted.map_or(0, |dt| dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_absolute_dates() {
        assert_eq!(parse_mmm_d_yyyy("Dec 5, 2026"), Some((2026, 12, 5)));
        assert_eq!(parse_mmm_d_yyyy("Nov 12, 2026"), Some((2026, 11, 12)));
        assert_eq!(parse_mmm_d_yyyy("dec 5, 2026"), None);
        assert_eq!(parse_mmm_d_yyyy("invalid"), None);
    }

    #[test]
    fn relative_dates_zero_seconds_and_millis() {
        let recorded_at = 1_796_495_881_296;
        assert_eq!(parse_date("1 day ago", recorded_at), 1_796_409_480_000);
        assert_eq!(parse_date("a day ago", recorded_at), 1_796_409_480_000);
        assert_eq!(parse_date("one hour ago", recorded_at), 1_796_492_280_000);
        assert_eq!(parse_date("30 seconds ago", recorded_at), 1_796_495_880_000);
    }
}
