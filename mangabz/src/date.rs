use std::sync::LazyLock;

use chrono::{Datelike, Duration, FixedOffset, NaiveDate, NaiveTime, TimeZone, Utc};
use regex::Regex;

const CST_OFFSET_SECONDS: i32 = 8 * 3600;

static RECENT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^[今昨前]天 [0-9]{2}:[0-9]{2}$").ok());

fn cst() -> Option<FixedOffset> {
    FixedOffset::east_opt(CST_OFFSET_SECONDS)
}

fn midnight(date: NaiveDate) -> i64 {
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| cst().and_then(|zone| zone.from_local_datetime(&naive).single()))
        .map_or(0, |dt| dt.timestamp_millis())
}

pub fn parse_date(source: &str, now_ms: i64) -> i64 {
    let Some(now) = Utc
        .timestamp_millis_opt(now_ms)
        .single()
        .and_then(|utc| cst().map(|zone| utc.with_timezone(&zone)))
    else {
        return 0;
    };
    if RECENT_RE.as_ref().is_some_and(|re| re.is_match(source))
        && let Some(parsed) = parse_recent(source, now.date_naive(), *now.offset())
    {
        return parsed;
    }
    let chars: Vec<char> = source.chars().collect();
    if chars.len() >= 6
        && chars.get(2) == Some(&'月')
        && let Some(parsed) = parse_month_day(&chars, now.year())
    {
        return parsed;
    }
    NaiveDate::parse_from_str(source, "%Y-%m-%d").map_or_else(|_| 0, midnight)
}

fn parse_recent(source: &str, today: NaiveDate, zone: FixedOffset) -> Option<i64> {
    let time = source.chars().skip(3).collect::<String>();
    let parsed = NaiveTime::parse_from_str(&time, "%H:%M").ok()?;
    let days = match source.chars().next()? {
        '昨' => 1,
        '前' => 2,
        _ => 0,
    };
    let naive = (today - Duration::days(days)).and_time(parsed);
    zone.from_local_datetime(&naive)
        .single()
        .map(|dt| dt.timestamp_millis())
}

fn parse_month_day(chars: &[char], year: i32) -> Option<i64> {
    let month_day: String = chars.iter().take(5).collect();
    let raw = format!("{year} {month_day}");
    NaiveDate::parse_from_str(&raw, "%Y %m月%d")
        .ok()
        .map(midnight)
}

#[cfg(test)]
mod tests {
    use chrono::{FixedOffset, TimeZone};

    use super::*;

    fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> i64 {
        FixedOffset::east_opt(CST_OFFSET_SECONDS)
            .unwrap()
            .with_ymd_and_hms(year, month, day, hour, minute, 0)
            .unwrap()
            .timestamp_millis()
    }

    #[test]
    fn full_dates_are_midnight_in_cst() {
        assert_eq!(parse_date("2023-02-09", 0), at(2023, 2, 9, 0, 0));
        assert_eq!(parse_date("not a date", 0), 0);
    }

    #[test]
    fn month_day_dates_use_the_current_year() {
        let now = at(2026, 3, 5, 12, 0);
        assert_eq!(parse_date("01月01号", now), at(2026, 1, 1, 0, 0));
        assert_eq!(parse_date("12月24號", now), at(2026, 12, 24, 0, 0));
    }

    #[test]
    fn recent_dates_shift_back_from_today() {
        let now = at(2026, 3, 5, 12, 30);
        assert_eq!(parse_date("今天 08:15", now), at(2026, 3, 5, 8, 15));
        assert_eq!(parse_date("昨天 21:40", now), at(2026, 3, 4, 21, 40));
        assert_eq!(parse_date("前天 00:05", now), at(2026, 3, 3, 0, 5));
    }

    #[test]
    fn recent_dates_follow_the_cst_day_not_utc() {
        let now = at(2026, 1, 2, 0, 30);
        assert_eq!(parse_date("昨天 23:00", now), at(2026, 1, 1, 23, 0));
    }
}
