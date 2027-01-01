use chrono::{FixedOffset, NaiveDateTime};

pub(crate) fn parse_chapter_date(raw: &str, tz_offset_hours: i32) -> i64 {
    let Some(offset) = FixedOffset::east_opt(tz_offset_hours * 3600) else {
        return 0;
    };
    NaiveDateTime::parse_from_str(raw.trim(), "%Y-%m-%d %H:%M:%S")
        .ok()
        .and_then(|naive| naive.and_local_timezone(offset).earliest())
        .map_or(0, |dt| dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_date_with_site_timezone() {
        let utc = parse_chapter_date("2026-01-15 12:00:00", 0);
        let istanbul = parse_chapter_date("2026-01-15 15:00:00", 3);
        let vietnam = parse_chapter_date("2026-01-15 19:00:00", 7);
        assert!(utc > 0);
        assert_eq!(utc, istanbul);
        assert_eq!(utc, vietnam);
    }

    #[test]
    fn returns_zero_for_invalid_dates() {
        assert_eq!(parse_chapter_date("", 3), 0);
        assert_eq!(parse_chapter_date("not-a-date", 3), 0);
    }
}
