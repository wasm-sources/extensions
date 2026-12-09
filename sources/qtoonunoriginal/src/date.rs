use chrono::{Local, NaiveDate, TimeZone};

#[must_use]
pub fn parse_iso_date(value: Option<&str>) -> i64 {
    let Some(value) = value else {
        return 0;
    };
    let trimmed = value.trim();
    if !is_iso_local_date(trimmed) {
        return 0;
    }
    let Ok(date) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .map_or(0, |date| date.timestamp_millis())
}

fn is_iso_local_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..].iter().all(u8::is_ascii_digit)
}

#[cfg(test)]
mod tests {
    use chrono::{Datelike, Timelike};

    use super::*;

    #[test]
    fn missing_and_malformed_dates_are_zero() {
        assert_eq!(parse_iso_date(None), 0);
        assert_eq!(parse_iso_date(Some("")), 0);
        assert_eq!(parse_iso_date(Some("yesterday")), 0);
        assert_eq!(parse_iso_date(Some("2026-2-3")), 0);
        assert_eq!(parse_iso_date(Some("2026-13-03")), 0);
    }

    #[test]
    fn dates_resolve_to_local_midnight() {
        let parsed = parse_iso_date(Some(" 2026-12-03 "));
        assert!(parsed > 0);
        let local = Local.timestamp_millis_opt(parsed).unwrap();
        assert_eq!(
            local.date_naive(),
            NaiveDate::from_ymd_opt(2026, 12, 3).unwrap()
        );
        assert_eq!((local.hour(), local.minute(), local.second()), (0, 0, 0));
        assert_eq!(local.year(), 2026);
    }

    #[test]
    fn consecutive_days_differ_by_one_day() {
        let first = parse_iso_date(Some("2026-12-01"));
        let second = parse_iso_date(Some("2026-12-03"));
        assert_eq!(second - first, 2 * 86_400_000);
    }
}
