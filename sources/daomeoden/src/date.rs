use chrono::{FixedOffset, NaiveDateTime, TimeZone};

const SITE_OFFSET_SECONDS: i32 = 7 * 3600;
const CHAPTER_FORMAT: &str = "%d.%m.%Y - %H:%M";

#[must_use]
pub(crate) fn parse_chapter_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    let Ok(naive) = NaiveDateTime::parse_from_str(raw.trim(), CHAPTER_FORMAT) else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(SITE_OFFSET_SECONDS) else {
        return 0;
    };
    match zone.from_local_datetime(&naive) {
        chrono::LocalResult::Single(value) => value.timestamp_millis(),
        chrono::LocalResult::Ambiguous(..) | chrono::LocalResult::None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dot_separated_dates_are_read_in_saigon_time() {
        assert_eq!(
            parse_chapter_date(Some("13.05.2023 - 08:34")),
            1_683_941_640_000
        );
        assert_eq!(
            parse_chapter_date(Some("27.12.2022 - 09:35")),
            1_672_108_500_000
        );
    }

    #[test]
    fn missing_or_malformed_dates_are_zero() {
        assert_eq!(parse_chapter_date(None), 0);
        assert_eq!(parse_chapter_date(Some("2023-05-13T15:34:16+07:00")), 0);
        assert_eq!(parse_chapter_date(Some("")), 0);
    }
}
