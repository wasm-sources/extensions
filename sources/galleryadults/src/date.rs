use std::sync::LazyLock;

use chrono::{
    DateTime, Datelike, Duration, Local, Months, NaiveDate, NaiveDateTime, TimeZone, Utc,
};
use regex::Regex;

static RELATIVE_NUM_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[0-9]*[^0-9]*([0-9]+)").ok());

pub(crate) fn parse_date(raw: Option<&str>, now_ms: i64) -> i64 {
    let Some(date) = raw else {
        return 0;
    };
    if let Ok(dt) = DateTime::parse_from_rfc3339(date) {
        return dt.timestamp_millis();
    }
    if starts_with_any(date, &["yesterday", "يوم واحد"]) {
        return midnight_offset(now_ms, -1);
    }
    if starts_with_any(date, &["today", "just now"]) {
        return midnight_offset(now_ms, 0);
    }
    if starts_with_any(date, &["يومين"]) {
        return midnight_offset(now_ms, -2);
    }
    if ends_with_any(date, &["ago", "atrás", "önce", "قبل"]) || starts_with_any(date, &["hace"])
    {
        return parse_relative_date(date, now_ms);
    }
    0
}

pub(crate) fn parse_iso_local_date(raw: Option<&str>) -> i64 {
    let Some(date) = raw.map(str::trim) else {
        return 0;
    };
    let Ok(naive_date) = NaiveDate::parse_from_str(date, "%Y-%m-%d") else {
        return 0;
    };
    naive_date
        .and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |dt| dt.timestamp_millis())
}

pub(crate) fn parse_datetime_utc(raw: Option<&str>) -> i64 {
    let Some(date) = raw.map(str::trim) else {
        return 0;
    };
    if let Ok(dt) = DateTime::parse_from_rfc3339(date) {
        return dt.timestamp_millis();
    }
    NaiveDateTime::parse_from_str(date, "%Y-%m-%d %H:%M:%S")
        .map_or(0, |naive| Utc.from_utc_datetime(&naive).timestamp_millis())
}

fn midnight_offset(now_ms: i64, days: i64) -> i64 {
    let Some(utc) = Utc.timestamp_millis_opt(now_ms).single() else {
        return 0;
    };
    let local = utc.with_timezone(&Local) + Duration::days(days);
    local
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |dt| dt.timestamp_millis())
}

fn parse_relative_date(date: &str, now_ms: i64) -> i64 {
    let number = RELATIVE_NUM_RE
        .as_ref()
        .and_then(|re| re.find(date))
        .and_then(|m| m.as_str().parse::<i64>().ok())
        .or_else(|| {
            date.split(' ')
                .next()
                .map(|s| s.replace("one", "1").replace('a', "1"))
                .and_then(|s| s.parse::<i64>().ok())
        });
    let Some(number) = number else {
        return 0;
    };
    let Some(utc) = Utc.timestamp_millis_opt(now_ms).single() else {
        return 0;
    };
    let local = utc.with_timezone(&Local);
    if contains_any(date, &["detik", "segundo", "second", "วินาที"]) {
        return (local - Duration::seconds(number)).timestamp_millis();
    }
    if contains_any(
        date,
        &["menit", "dakika", "min", "minute", "minuto", "นาที", "دقائق"],
    ) {
        return (local - Duration::minutes(number)).timestamp_millis();
    }
    if contains_any(
        date,
        &[
            "jam",
            "saat",
            "heure",
            "hora",
            "hour",
            "ชั่วโมง",
            "giờ",
            "ore",
            "ساعة",
            "小时",
        ],
    ) {
        return (local - Duration::hours(number)).timestamp_millis();
    }
    if contains_any(
        date,
        &[
            "hari",
            "gün",
            "jour",
            "día",
            "dia",
            "day",
            "วัน",
            "ngày",
            "giorni",
            "أيام",
            "天",
        ],
    ) {
        return (local - Duration::days(number)).timestamp_millis();
    }
    if contains_any(date, &["week", "semana"]) {
        return (local - Duration::days(number * 7)).timestamp_millis();
    }
    if contains_any(date, &["month", "mes"]) {
        let months = u32::try_from(number).unwrap_or(0);
        return local
            .checked_sub_months(Months::new(months))
            .map_or(0, |dt| dt.timestamp_millis());
    }
    if contains_any(date, &["year", "año"]) {
        let target_year = local
            .year()
            .saturating_sub(i32::try_from(number).unwrap_or(0));
        return local
            .with_year(target_year)
            .map_or(0, |dt| dt.timestamp_millis());
    }
    0
}

fn contains_any(haystack: &str, words: &[&str]) -> bool {
    let lower = haystack.to_lowercase();
    words.iter().any(|w| lower.contains(&w.to_lowercase()))
}

fn starts_with_any(haystack: &str, words: &[&str]) -> bool {
    let lower = haystack.to_lowercase();
    words.iter().any(|w| lower.starts_with(&w.to_lowercase()))
}

fn ends_with_any(haystack: &str, words: &[&str]) -> bool {
    let lower = haystack.to_lowercase();
    words.iter().any(|w| lower.ends_with(&w.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_relative_and_utc_dates() {
        let now = 1_700_000_000_000_i64;
        assert_eq!(parse_date(Some("2 hours ago"), now), now - 7_200_000);
        assert_eq!(parse_date(Some("3 days ago"), now), now - 259_200_000);
        assert_eq!(
            parse_datetime_utc(Some("2024-01-02 03:04:05")),
            1_704_164_645_000
        );
        assert_eq!(
            parse_datetime_utc(Some("2024-01-02T03:04:05Z")),
            1_704_164_645_000
        );
        assert_eq!(parse_date(None, now), 0);
    }
}
