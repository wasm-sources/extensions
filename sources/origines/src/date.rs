use std::sync::LazyLock;

use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, TimeZone, Utc};
use regex::Regex;

const CET_OFFSET_SECS: i32 = 3600;
const CEST_OFFSET_SECS: i32 = 7200;

static DATE_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"([0-9]{1,2})\s+(\p{L}+)\.?(?:\s+([0-9]{4}))?").ok());

fn month_number(month: &str) -> Option<u32> {
    let name = month.to_lowercase();
    if name.starts_with("jan") {
        Some(1)
    } else if name.starts_with("fev") || name.starts_with("fév") {
        Some(2)
    } else if name.starts_with("mar") {
        Some(3)
    } else if name.starts_with("avr") {
        Some(4)
    } else if name.starts_with("mai") {
        Some(5)
    } else if name.starts_with("juin") {
        Some(6)
    } else if name.starts_with("juil") {
        Some(7)
    } else if name.starts_with("ao") {
        Some(8)
    } else if name.starts_with("sep") {
        Some(9)
    } else if name.starts_with("oct") {
        Some(10)
    } else if name.starts_with("nov") {
        Some(11)
    } else if name.starts_with("dec") || name.starts_with("déc") {
        Some(12)
    } else {
        None
    }
}

fn last_sunday_of_31_day_month(year: i32, month: u32) -> Option<NaiveDate> {
    let last = NaiveDate::from_ymd_opt(year, month, 31)?;
    let offset = last.weekday().num_days_from_sunday();
    NaiveDate::from_ymd_opt(year, month, 31 - offset)
}

fn paris_today(now_ms: i64) -> Option<NaiveDate> {
    let utc = DateTime::<Utc>::from_timestamp_millis(now_ms)?;
    let year = utc.year();
    let dst_start = last_sunday_of_31_day_month(year, 3)?.and_hms_opt(1, 0, 0)?;
    let dst_end = last_sunday_of_31_day_month(year, 10)?.and_hms_opt(1, 0, 0)?;
    let naive_utc = utc.naive_utc();
    let offset_secs = if naive_utc >= dst_start && naive_utc < dst_end {
        CEST_OFFSET_SECS
    } else {
        CET_OFFSET_SECS
    };
    let offset = FixedOffset::east_opt(offset_secs)?;
    Some(utc.with_timezone(&offset).date_naive())
}

fn paris_start_of_day_millis(date: NaiveDate) -> Option<i64> {
    let year = date.year();
    let dst_start = last_sunday_of_31_day_month(year, 3)?;
    let dst_end = last_sunday_of_31_day_month(year, 10)?;
    let offset_secs = if date > dst_start && date <= dst_end {
        CEST_OFFSET_SECS
    } else {
        CET_OFFSET_SECS
    };
    let offset = FixedOffset::east_opt(offset_secs)?;
    let midnight = date.and_hms_opt(0, 0, 0)?;
    offset
        .from_local_datetime(&midnight)
        .earliest()
        .map(|dt| dt.timestamp_millis())
}

#[must_use]
pub(crate) fn parse_chapter_date(date: Option<&str>, now_ms: i64) -> i64 {
    let Some(captures) = DATE_REGEX
        .as_ref()
        .and_then(|re| re.captures(date.unwrap_or_default()))
    else {
        return 0;
    };
    let Some(day) = captures.get(1).and_then(|m| m.as_str().parse::<u32>().ok()) else {
        return 0;
    };
    let Some(month) = captures.get(2).and_then(|m| month_number(m.as_str())) else {
        return 0;
    };
    let Some(today) = paris_today(now_ms) else {
        return 0;
    };
    let year_match = captures.get(3).map(|m| m.as_str());
    let year = year_match
        .and_then(|y| y.parse::<i32>().ok())
        .unwrap_or_else(|| today.year());
    let Some(mut chapter_date) = NaiveDate::from_ymd_opt(year, month, day) else {
        return 0;
    };
    if year_match.is_none() && chapter_date > today {
        let Some(prev) = chapter_date
            .with_year(year - 1)
            .or_else(|| NaiveDate::from_ymd_opt(year - 1, 2, 28))
        else {
            return 0;
        };
        chapter_date = prev;
    }
    paris_start_of_day_millis(chapter_date).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEC_2026_MS: i64 = 1_796_549_615_099;

    #[test]
    fn parses_full_french_dates_with_paris_dst() {
        assert_eq!(
            parse_chapter_date(Some("18 Novembre 2026"), DEC_2026_MS),
            1_794_956_400_000
        );
        assert_eq!(
            parse_chapter_date(Some("11 Octobre 2026"), DEC_2026_MS),
            1_791_669_600_000
        );
        assert_eq!(
            parse_chapter_date(Some("8 Août 2026"), DEC_2026_MS),
            1_786_140_000_000
        );
    }

    #[test]
    fn yearless_future_date_rolls_back_one_year() {
        assert_eq!(
            parse_chapter_date(Some("15 Décembre"), DEC_2026_MS),
            parse_chapter_date(Some("15 Décembre 2025"), DEC_2026_MS)
        );
        assert_eq!(
            parse_chapter_date(Some("18 Nov."), DEC_2026_MS),
            1_794_956_400_000
        );
    }

    #[test]
    fn invalid_dates_return_zero() {
        assert_eq!(parse_chapter_date(None, DEC_2026_MS), 0);
        assert_eq!(parse_chapter_date(Some("31 Février 2026"), DEC_2026_MS), 0);
        assert_eq!(parse_chapter_date(Some("unknown"), DEC_2026_MS), 0);
    }
}
