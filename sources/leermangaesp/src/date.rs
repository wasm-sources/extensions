use chrono::{FixedOffset, NaiveDate, TimeZone};

const SITE_OFFSET_SECS: i32 = 7 * 3600;

#[must_use]
pub(crate) fn parse_chapter_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%B %d, %Y") else {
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

    #[test]
    fn parses_full_month_dates_at_the_site_midnight() {
        assert_eq!(parse_chapter_date("December 6, 2026"), 1_796_490_000_000);
        assert_eq!(parse_chapter_date("November 28, 2026"), 1_795_798_800_000);
        assert_eq!(
            parse_chapter_date("  November 14, 2026 "),
            1_794_589_200_000
        );
    }

    #[test]
    fn unparsable_dates_are_zero() {
        assert_eq!(parse_chapter_date(""), 0);
        assert_eq!(parse_chapter_date("06/12/2026"), 0);
        assert_eq!(parse_chapter_date("Febuary 6, 2026"), 0);
    }
}
