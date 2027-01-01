use chrono::{DateTime, FixedOffset, Months, NaiveDate, TimeDelta, Utc};

const JAKARTA_OFFSET_SECS: i32 = 7 * 3600;

#[must_use]
pub(crate) fn parse_chapter_date(date: &str, now_ms: i64) -> i64 {
    if date.contains("yang lalu") {
        parse_relative_date(date, now_ms)
    } else {
        parse_absolute_date(date)
    }
}

fn parse_relative_date(date: &str, now_ms: i64) -> i64 {
    let Some(value) = date
        .split(' ')
        .next()
        .map(str::trim)
        .and_then(|s| s.parse::<i32>().ok())
    else {
        return 0;
    };
    let Some(now) = DateTime::<Utc>::from_timestamp_millis(now_ms) else {
        return 0;
    };
    let adjusted = if date.contains("detik") {
        Some(now - TimeDelta::seconds(i64::from(value)))
    } else if date.contains("menit") {
        Some(now - TimeDelta::minutes(i64::from(value)))
    } else if date.contains("jam") {
        Some(now - TimeDelta::hours(i64::from(value)))
    } else if date.contains("hari") {
        Some(now - TimeDelta::days(i64::from(value)))
    } else if date.contains("minggu") {
        Some(now - TimeDelta::days(i64::from(value) * 7))
    } else if date.contains("bulan") {
        shift_months(now, -value)
    } else if date.contains("tahun") {
        value
            .checked_mul(12)
            .and_then(|months| shift_months(now, -months))
    } else {
        None
    };
    adjusted.map_or(0, |dt| dt.timestamp_millis())
}

fn shift_months(dt: DateTime<Utc>, delta: i32) -> Option<DateTime<Utc>> {
    if delta < 0 {
        dt.checked_sub_months(Months::new(delta.unsigned_abs()))
    } else {
        dt.checked_add_months(Months::new(delta.unsigned_abs()))
    }
}

fn parse_absolute_date(date: &str) -> i64 {
    let Ok(naive) = NaiveDate::parse_from_str(date, "%b %d, %Y") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(JAKARTA_OFFSET_SECS) else {
        return 0;
    };
    let Some(dt) = naive.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    dt.and_local_timezone(offset)
        .single()
        .map_or(0, |zdt| zdt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_relative_indonesian_dates() {
        let now = 1_796_549_232_863;
        assert_eq!(
            parse_chapter_date("5 tahun yang lalu", now),
            1_638_782_832_863
        );
        assert_eq!(
            parse_chapter_date("6 tahun yang lalu", now),
            1_607_246_832_863
        );
        assert_eq!(
            parse_chapter_date("30 detik yang lalu", now),
            now - 30 * 1_000
        );
        assert_eq!(
            parse_chapter_date("15 menit yang lalu", now),
            now - 15 * 60 * 1_000
        );
        assert_eq!(
            parse_chapter_date("3 jam yang lalu", now),
            now - 3 * 3_600 * 1_000
        );
        assert_eq!(
            parse_chapter_date("2 hari yang lalu", now),
            now - 2 * 86_400 * 1_000
        );
        assert_eq!(
            parse_chapter_date("2 minggu yang lalu", now),
            now - 14 * 86_400 * 1_000
        );
        assert_eq!(parse_chapter_date("abc hari yang lalu", now), 0);
        assert_eq!(parse_chapter_date("2 abad yang lalu", now), 0);
    }

    #[test]
    fn parses_absolute_us_dates_in_jakarta_timezone() {
        assert_eq!(parse_chapter_date("Dec 6, 2026", 0), 1_796_490_000_000);
        assert_eq!(parse_chapter_date("Jan 15, 2025", 0), 1_736_874_000_000);
        assert_eq!(parse_chapter_date("not a date", 0), 0);
    }
}
