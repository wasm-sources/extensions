use chrono::{DateTime, FixedOffset, Months, NaiveDate, TimeDelta, TimeZone, Utc};

const SITE_OFFSET_SECS: i32 = 7 * 3600;

#[must_use]
pub(crate) fn parse_date(raw: &str, now_ms: i64) -> i64 {
    let clean = raw.trim().to_lowercase();
    if clean.is_empty() {
        return 0;
    }
    let relative = [
        ("detik", Unit::Seconds),
        ("menit", Unit::Minutes),
        ("jam", Unit::Hours),
        ("hari", Unit::Days),
        ("minggu", Unit::Weeks),
        ("bulan", Unit::Months),
        ("tahun", Unit::Years),
    ];
    if let Some((word, unit)) = relative.into_iter().find(|(word, _)| clean.contains(word)) {
        let amount = amount_before(&clean, word);
        return shift(now_ms, amount, &unit);
    }
    if clean.contains('/') {
        return parse_absolute(&clean);
    }
    0
}

enum Unit {
    Seconds,
    Minutes,
    Hours,
    Days,
    Weeks,
    Months,
    Years,
}

fn amount_before(text: &str, word: &str) -> u32 {
    let head = text.split_once(word).map_or(text, |(head, _)| head).trim();
    head.parse().unwrap_or(1)
}

fn shift(now_ms: i64, amount: u32, unit: &Unit) -> i64 {
    let Some(now) = timestamp(now_ms) else {
        return 0;
    };
    let shifted = match unit {
        Unit::Seconds => now.checked_sub_signed(TimeDelta::seconds(i64::from(amount))),
        Unit::Minutes => now.checked_sub_signed(TimeDelta::minutes(i64::from(amount))),
        Unit::Hours => now.checked_sub_signed(TimeDelta::hours(i64::from(amount))),
        Unit::Days => now.checked_sub_signed(TimeDelta::days(i64::from(amount))),
        Unit::Weeks => now.checked_sub_signed(TimeDelta::weeks(i64::from(amount))),
        Unit::Months => now.checked_sub_months(Months::new(amount)),
        Unit::Years => now.checked_sub_months(Months::new(amount.saturating_mul(12))),
    };
    shifted.map_or(0, |date| date.timestamp_millis())
}

fn timestamp(now_ms: i64) -> Option<DateTime<FixedOffset>> {
    let utc = Utc.timestamp_millis_opt(now_ms).single()?;
    Some(utc.with_timezone(&FixedOffset::east_opt(SITE_OFFSET_SECS)?))
}

fn parse_absolute(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text, "%d/%m/%Y") else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    FixedOffset::east_opt(SITE_OFFSET_SECS)
        .and_then(|zone| zone.from_local_datetime(&naive).single())
        .map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_586_925_343;

    #[test]
    fn relative_indonesian_units_count_back_from_the_clock() {
        assert_eq!(parse_date("10 detik lalu", NOW), NOW - 10_000);
        assert_eq!(parse_date("5 menit lalu", NOW), NOW - 300_000);
        assert_eq!(parse_date("2 jam lalu", NOW), NOW - 7_200_000);
        assert_eq!(parse_date("3 hari lalu", NOW), NOW - 259_200_000);
        assert_eq!(parse_date("1 minggu lalu", NOW), NOW - 604_800_000);
        assert_eq!(parse_date("1 bulan lalu", NOW), 1_793_994_925_343);
        assert_eq!(parse_date("2 tahun lalu", NOW), 1_733_514_925_343);
    }

    #[test]
    fn absolute_dates_use_the_slash_format_at_site_midnight() {
        assert_eq!(parse_date("14/08/2025", 0), 1_755_104_400_000);
        assert_eq!(parse_date(" 01/01/2024 ", 0), 1_704_042_000_000);
    }

    #[test]
    fn unknown_text_is_zero() {
        assert_eq!(parse_date("", NOW), 0);
        assert_eq!(parse_date("kemarin", NOW), 0);
        assert_eq!(parse_date("2025-08-14", NOW), 0);
    }

    #[test]
    fn missing_numbers_default_to_one() {
        assert_eq!(parse_date("jam lalu", NOW), NOW - 3_600_000);
    }
}
