use std::sync::LazyLock;

use chrono::{FixedOffset, NaiveDate, TimeZone};
use regex::Regex;

static NUMBER_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\d+").ok());

const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_HOUR: i64 = 3_600;
const SECONDS_PER_DAY: i64 = 86_400;

pub(crate) fn parse_chapter_date(text: Option<&str>, now: i64) -> i64 {
    let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
        return 0;
    };
    if let Some(value) = parse_relative_date(text, now) {
        return value;
    }
    NaiveDate::parse_from_str(text.trim(), "%d/%m/%Y")
        .ok()
        .and_then(|date| {
            let midnight = date.and_hms_opt(0, 0, 0)?;
            let zone = FixedOffset::east_opt(7 * 3_600)?;
            zone.from_local_datetime(&midnight)
                .single()
                .map(|when| when.timestamp_millis())
        })
        .unwrap_or(0)
}

fn parse_relative_date(text: &str, now: i64) -> Option<i64> {
    let value = text.to_lowercase();
    if value.contains("vừa xong") {
        return Some(now);
    }
    let raw = NUMBER_RE.as_ref()?.find(&value)?.as_str();
    let amount: i64 = raw.parse().ok()?;
    let seconds = if value.contains("giây") {
        amount
    } else if value.contains("phút") {
        amount * SECONDS_PER_MINUTE
    } else if value.contains("giờ") {
        amount * SECONDS_PER_HOUR
    } else if value.contains("ngày") {
        amount * SECONDS_PER_DAY
    } else if value.contains("tuần") {
        amount * 7 * SECONDS_PER_DAY
    } else if value.contains("tháng") {
        amount * 30 * SECONDS_PER_DAY
    } else if value.contains("năm") {
        amount * 365 * SECONDS_PER_DAY
    } else {
        return None;
    };
    Some(now - seconds.saturating_mul(1_000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_dates_count_back_from_now() {
        let now = 1_796_587_758_645;
        assert_eq!(
            parse_chapter_date(Some("2 năm trước"), now),
            now - 730 * SECONDS_PER_DAY * 1_000
        );
        assert_eq!(
            parse_chapter_date(Some("3 tuần trước"), now),
            now - 21 * SECONDS_PER_DAY * 1_000
        );
        assert_eq!(
            parse_chapter_date(Some("5 giờ trước"), now),
            now - 5 * SECONDS_PER_HOUR * 1_000
        );
        assert_eq!(parse_chapter_date(Some("vừa xong"), now), now);
    }

    #[test]
    fn absolute_dates_use_the_vietnam_zone() {
        assert_eq!(parse_chapter_date(Some("06/12/2026"), 0), 1_796_490_000_000);
    }

    #[test]
    fn unknown_text_parses_to_zero() {
        assert_eq!(parse_chapter_date(Some("hôm qua"), 0), 0);
        assert_eq!(parse_chapter_date(None, 0), 0);
    }
}
