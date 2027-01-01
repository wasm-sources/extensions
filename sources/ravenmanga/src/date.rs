use std::sync::LazyLock;

use chrono::{Datelike, Days, Duration, Local, Months, TimeZone};
use regex::Regex;

static NUMBER_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[0-9]+").ok());

pub(crate) fn parse_relative_date(text: &str, now_ms: i64) -> i64 {
    let Some(number) = NUMBER_RE
        .as_ref()
        .and_then(|regex| regex.find(text))
        .and_then(|found| found.as_str().parse::<i64>().ok())
    else {
        return 0;
    };
    let Some(now) = Local.timestamp_millis_opt(now_ms).single() else {
        return 0;
    };
    let lower = text.to_lowercase();
    let result = if lower.contains("segundo") {
        Some(now - Duration::seconds(number))
    } else if lower.contains("minuto") {
        Some(now - Duration::minutes(number))
    } else if lower.contains("hora") {
        Some(now - Duration::hours(number))
    } else if lower.contains("día") || lower.contains("dia") {
        days_before(now, number)
    } else if lower.contains("semana") {
        days_before(now, number.saturating_mul(7))
    } else if lower.contains("mes") {
        months_before(now, number)
    } else if lower.contains("año") {
        years_before(now, number)
    } else {
        None
    };
    result.map_or(0, |date| date.timestamp_millis())
}

fn days_before(now: chrono::DateTime<Local>, number: i64) -> Option<chrono::DateTime<Local>> {
    let days = u64::try_from(number).ok()?;
    now.checked_sub_days(Days::new(days))
}

fn months_before(now: chrono::DateTime<Local>, number: i64) -> Option<chrono::DateTime<Local>> {
    let months = u32::try_from(number).ok()?;
    now.checked_sub_months(Months::new(months))
}

fn years_before(now: chrono::DateTime<Local>, number: i64) -> Option<chrono::DateTime<Local>> {
    let years = i32::try_from(number).ok()?;
    now.with_year(now.year() - years)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> chrono::DateTime<Local> {
        Local
            .with_ymd_and_hms(2026, 12, 6, 17, 41, 44)
            .single()
            .unwrap()
    }

    fn parse(text: &str) -> i64 {
        parse_relative_date(text, now().timestamp_millis())
    }

    #[test]
    fn hours_and_weeks_and_months_subtract_from_now() {
        assert_eq!(
            parse("7 horas antes"),
            (now() - Duration::hours(7)).timestamp_millis()
        );
        assert_eq!(
            parse("3 semanas antes"),
            (now() - Duration::days(21)).timestamp_millis()
        );
        assert_eq!(
            parse("1 mes antes"),
            now()
                .checked_sub_months(Months::new(1))
                .unwrap()
                .timestamp_millis()
        );
    }

    #[test]
    fn days_years_and_seconds_are_matched_case_insensitively() {
        assert_eq!(
            parse("Hace 2 DÍAS"),
            (now() - Duration::days(2)).timestamp_millis()
        );
        assert_eq!(
            parse("5 segundos antes"),
            (now() - Duration::seconds(5)).timestamp_millis()
        );
        assert_eq!(
            parse("1 año antes"),
            now().with_year(2025).unwrap().timestamp_millis()
        );
    }

    #[test]
    fn unknown_text_has_no_date() {
        assert_eq!(parse("ayer"), 0);
        assert_eq!(parse(""), 0);
    }
}
