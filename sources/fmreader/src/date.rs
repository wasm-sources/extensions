use chrono::{Days, Duration, Local, Months, NaiveDate, TimeZone, Timelike, Utc};

#[must_use]
pub(crate) fn parse_relative_date(
    date: &str,
    now_ms: i64,
    value_index: usize,
    word_index: usize,
    plural_only: bool,
) -> i64 {
    let parts: Vec<&str> = date.split(' ').collect();
    let Some(value) = parts
        .get(value_index)
        .and_then(|raw| raw.parse::<i64>().ok())
    else {
        return 0;
    };
    let Some(raw_word) = parts.get(word_index).copied() else {
        return 0;
    };
    let Some(utc) = Utc.timestamp_millis_opt(now_ms).single() else {
        return 0;
    };
    let local = utc.with_timezone(&Local);
    let Some(zeroed) = local.with_second(0).and_then(|dt| dt.with_nanosecond(0)) else {
        return 0;
    };
    let adjusted = if plural_only {
        apply_plural_only(zeroed, raw_word, value)
    } else {
        let word = normalize_unit(raw_word);
        apply_unit(zeroed, word, value)
    };
    adjusted.map_or(0, |dt| dt.timestamp_millis())
}

fn normalize_unit(raw: &str) -> &str {
    if let Some((before, _)) = raw.split_once('(') {
        before
    } else if let Some((before, _)) = raw.split_once('s') {
        before
    } else {
        raw
    }
}

fn apply_plural_only(
    base: chrono::DateTime<Local>,
    word: &str,
    value: i64,
) -> Option<chrono::DateTime<Local>> {
    match word {
        "mins" | "minutes" => Some(base - Duration::minutes(value)),
        "hours" => Some(base - Duration::hours(value)),
        "days" => sub_calendar_days(base, value),
        "weeks" => sub_calendar_days(base, value.checked_mul(7)?),
        "months" => sub_calendar_months(base, value),
        "years" => sub_calendar_months(base, value.checked_mul(12)?),
        _ => None,
    }
}

fn apply_unit(
    base: chrono::DateTime<Local>,
    word: &str,
    value: i64,
) -> Option<chrono::DateTime<Local>> {
    match word {
        "min" | "minute" | "phút" | "minuto" | "dakika" => Some(base - Duration::minutes(value)),
        "hour" | "giờ" | "hora" | "saat" => Some(base - Duration::hours(value)),
        "day" | "ngày" | "día" | "gün" => sub_calendar_days(base, value),
        "week" | "tuần" | "semana" | "hafta" => sub_calendar_days(base, value.checked_mul(7)?),
        "month" | "tháng" | "mes" | "ay" => sub_calendar_months(base, value),
        "year" | "năm" | "año" | "yıl" => sub_calendar_months(base, value.checked_mul(12)?),
        _ => None,
    }
}

fn sub_calendar_days(base: chrono::DateTime<Local>, days: i64) -> Option<chrono::DateTime<Local>> {
    let naive_date = if days >= 0 {
        let count = u64::try_from(days).ok()?;
        base.date_naive().checked_sub_days(Days::new(count))?
    } else {
        let count = u64::try_from(days.checked_neg()?).ok()?;
        base.date_naive().checked_add_days(Days::new(count))?
    };
    let naive = naive_date.and_hms_opt(base.hour(), base.minute(), 0)?;
    Local.from_local_datetime(&naive).earliest()
}

fn sub_calendar_months(
    base: chrono::DateTime<Local>,
    months: i64,
) -> Option<chrono::DateTime<Local>> {
    let naive_date = if months >= 0 {
        let count = u32::try_from(months).ok()?;
        base.date_naive().checked_sub_months(Months::new(count))?
    } else {
        let count = u32::try_from(months.checked_neg()?).ok()?;
        base.date_naive().checked_add_months(Months::new(count))?
    };
    let naive = naive_date.and_hms_opt(base.hour(), base.minute(), 0)?;
    Local.from_local_datetime(&naive).earliest()
}

#[must_use]
pub(crate) fn parse_absolute_date(raw: &str) -> i64 {
    let mut parts = raw.trim().split('/');
    let Some(day) = parts.next().and_then(parse_1_or_2_digits) else {
        return 0;
    };
    let Some(month) = parts.next().and_then(parse_1_or_2_digits) else {
        return 0;
    };
    let Some(year) = parts.next().and_then(parse_4_digits) else {
        return 0;
    };
    if parts.next().is_some() {
        return 0;
    }
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |dt| dt.timestamp_millis())
}

fn parse_1_or_2_digits(s: &str) -> Option<u32> {
    if !matches!(s.len(), 1 | 2) || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn parse_4_digits(s: &str) -> Option<i32> {
    if s.len() != 4 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_relative_dates_and_zeroes_seconds() {
        let now = Local
            .with_ymd_and_hms(2026, 6, 15, 14, 30, 45)
            .earliest()
            .unwrap()
            .timestamp_millis();
        let expected_2h = Local
            .with_ymd_and_hms(2026, 6, 15, 12, 30, 0)
            .earliest()
            .unwrap()
            .timestamp_millis();
        assert_eq!(
            parse_relative_date("2 hours ago", now, 0, 1, false),
            expected_2h
        );
        assert_eq!(
            parse_relative_date("2 hour(s) ago", now, 0, 1, false),
            expected_2h
        );
        assert_eq!(
            parse_relative_date("2 hours ago", now, 0, 1, true),
            expected_2h
        );
        assert_eq!(parse_relative_date("1 hour ago", now, 0, 1, true), 0);
    }

    #[test]
    fn parses_absolute_dmy_dates() {
        let expected = Local
            .with_ymd_and_hms(2025, 3, 7, 0, 0, 0)
            .earliest()
            .unwrap()
            .timestamp_millis();
        assert_eq!(parse_absolute_date("7/3/2025"), expected);
        assert_eq!(parse_absolute_date("07/03/2025"), expected);
        assert_eq!(parse_absolute_date("invalid"), 0);
    }
}
