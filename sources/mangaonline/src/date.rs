use std::sync::LazyLock;

use chrono::{DateTime, Datelike, Days, LocalResult, Months, NaiveDate, TimeZone, Utc};
use chrono_tz::America::Sao_Paulo;
use regex::Regex;

static DAY_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\d{1,2}) DE ([A-Z]{3})").ok());
static AGO_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"há (\d+) (\S+)").ok());

const MONTHS: [&str; 12] = [
    "JAN", "FEV", "MAR", "ABR", "MAI", "JUN", "JUL", "AGO", "SET", "OUT", "NOV", "DEZ",
];

pub(crate) fn parse_date(ago: Option<&str>, day: Option<&str>, now_ms: i64) -> i64 {
    let Some(captures) = DAY_RE.as_ref().and_then(|re| re.captures(day?)) else {
        return 0;
    };
    let Some(day_of_month) = captures.get(1).and_then(|m| m.as_str().parse::<u32>().ok()) else {
        return 0;
    };
    let Some(month_name) = captures.get(2).map(|m| m.as_str()) else {
        return 0;
    };
    let Some(month) = MONTHS
        .iter()
        .position(|name| *name == month_name)
        .and_then(|index| u32::try_from(index).ok())
        .map(|index| index + 1)
    else {
        return 0;
    };
    let Some(now) = DateTime::<Utc>::from_timestamp_millis(now_ms) else {
        return 0;
    };
    let today = now.with_timezone(&Sao_Paulo).date_naive();
    let approx = approximate(today, ago.unwrap_or_default());
    let Some(mut date) = NaiveDate::from_ymd_opt(approx.year(), month, day_of_month) else {
        return 0;
    };
    if date > add_months(approx, 6) {
        date = add_months(date, -12);
    } else if date < add_months(approx, -6) {
        date = add_months(date, 12);
    }
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    match Sao_Paulo.from_local_datetime(&midnight) {
        LocalResult::Single(datetime) => datetime.timestamp_millis(),
        LocalResult::Ambiguous(first, _) => first.timestamp_millis(),
        LocalResult::None => 0,
    }
}

fn approximate(today: NaiveDate, ago: &str) -> NaiveDate {
    let Some(captures) = AGO_RE.as_ref().and_then(|re| re.captures(ago)) else {
        return today;
    };
    let Some(amount) = captures.get(1).and_then(|m| m.as_str().parse::<u64>().ok()) else {
        return today;
    };
    match captures.get(2).map(|m| m.as_str()) {
        Some("dia" | "dias") => sub_days(today, amount),
        Some("semana" | "semanas") => sub_days(today, amount.saturating_mul(7)),
        Some("mês" | "meses") => sub_months(today, amount),
        Some("ano" | "anos") => sub_months(today, amount.saturating_mul(12)),
        _ => today,
    }
}

fn sub_days(date: NaiveDate, days: u64) -> NaiveDate {
    u32::try_from(days)
        .ok()
        .and_then(|days| date.checked_sub_days(Days::new(u64::from(days))))
        .unwrap_or(date)
}

fn sub_months(date: NaiveDate, months: u64) -> NaiveDate {
    i32::try_from(months)
        .ok()
        .map_or(date, |months| add_months(date, -months))
}

fn add_months(date: NaiveDate, months: i32) -> NaiveDate {
    let total = date.year().saturating_mul(12) + date.month0().cast_signed() + months;
    let year = total.div_euclid(12);
    let month = u32::try_from(total.rem_euclid(12)).map_or(0, |month| month + 1);
    let day = date.day().min(last_day(year, month));
    NaiveDate::from_ymd_opt(year, month, day).unwrap_or(date)
}

fn last_day(year: i32, month: u32) -> u32 {
    NaiveDate::from_ymd_opt(year, month, 1)
        .and_then(|first| first.checked_add_months(Months::new(1)))
        .and_then(|next| next.pred_opt())
        .map_or(28, |last| last.day())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECORDED_AT: i64 = 1_796_556_201_480;

    #[test]
    fn parses_a_day_and_relative_age() {
        assert_eq!(
            parse_date(Some("há 1 mês"), Some("27 DE OUT."), RECORDED_AT),
            1_793_070_000_000
        );
    }

    #[test]
    fn the_age_only_picks_the_year() {
        let now = parse_date(None, Some("27 DE OUT."), RECORDED_AT);
        assert_eq!(now, 1_793_070_000_000);
    }

    #[test]
    fn a_date_ahead_of_the_age_moves_to_the_previous_year() {
        let january = 1_767_999_600_000;
        let parsed = parse_date(Some("há 1 mês"), Some("20 DE DEZ."), january);
        let expected = Sao_Paulo
            .with_ymd_and_hms(2025, 12, 20, 0, 0, 0)
            .single()
            .map(|datetime| datetime.timestamp_millis());
        assert_eq!(Some(parsed), expected);
    }

    #[test]
    fn a_date_behind_the_age_moves_to_the_next_year() {
        let parsed = parse_date(Some("há 1 mês"), Some("05 DE JAN."), RECORDED_AT);
        let expected = Sao_Paulo
            .with_ymd_and_hms(2027, 1, 5, 0, 0, 0)
            .single()
            .map(|datetime| datetime.timestamp_millis());
        assert_eq!(Some(parsed), expected);
    }

    #[test]
    fn missing_or_unknown_parts_are_zero() {
        assert_eq!(parse_date(Some("há 1 mês"), None, RECORDED_AT), 0);
        assert_eq!(parse_date(None, Some("27 DE XYZ"), RECORDED_AT), 0);
        assert_eq!(parse_date(None, Some("27 OUT"), RECORDED_AT), 0);
    }

    #[test]
    fn month_arithmetic_clamps_the_day() {
        let january_end = NaiveDate::from_ymd_opt(2026, 1, 31).unwrap();
        assert_eq!(
            add_months(january_end, -1),
            NaiveDate::from_ymd_opt(2025, 12, 31).unwrap()
        );
    }
}
