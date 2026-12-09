use chrono::{NaiveDate, NaiveTime};

#[must_use]
pub fn parse_iso_date(value: &str) -> i64 {
    let trimmed = value.trim();
    if !is_iso_local_date(trimmed) {
        return 0;
    }
    NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").map_or(0, |date| {
        date.and_time(NaiveTime::MIN).and_utc().timestamp_millis()
    })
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
    use super::*;

    #[test]
    fn dates_are_utc_midnight() {
        assert_eq!(parse_iso_date("2024-12-03"), 1_733_184_000_000);
        assert_eq!(parse_iso_date(" 2026-10-30 "), 1_793_318_400_000);
    }

    #[test]
    fn missing_and_malformed_dates_are_zero() {
        assert_eq!(parse_iso_date(""), 0);
        assert_eq!(parse_iso_date("2026-2-3"), 0);
        assert_eq!(parse_iso_date("2026-13-03"), 0);
    }
}
