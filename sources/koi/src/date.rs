use std::sync::LazyLock;

use chrono::{FixedOffset, NaiveDate, TimeZone};
use regex::Regex;

const VIETNAM_OFFSET_SECS: i32 = 7 * 3600;

static MEDAM_DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[0-9]{2}/[0-9]{2}/[0-9]{2}").ok());

fn parse_with_format(input: &str, fmt: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(input, fmt) else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(VIETNAM_OFFSET_SECS) else {
        return 0;
    };
    offset
        .from_local_datetime(&naive)
        .single()
        .map_or(0, |dt| dt.timestamp_millis())
}

pub(crate) fn parse_chapter_date(date: Option<&str>) -> i64 {
    let Some(raw) = date.map(str::trim) else {
        return 0;
    };
    let year_len = raw.rsplit_once('/').map_or(0, |(_, y)| y.len());
    if year_len == 2 {
        return parse_with_format(raw, "%d/%m/%y");
    }
    let long = parse_with_format(raw, "%d/%m/%Y");
    if long != 0 {
        return long;
    }
    parse_with_format(raw, "%d/%m/%y")
}

pub(crate) fn parse_medam_chapter_date(chapter_meta: &str) -> i64 {
    let Some(re) = MEDAM_DATE_RE.as_ref() else {
        return 0;
    };
    let Some(matched) = re.find(chapter_meta) else {
        return 0;
    };
    parse_with_format(matched.as_str(), "%d/%m/%y")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dd_mm_yyyy_in_vietnam_timezone() {
        assert_eq!(parse_chapter_date(Some("29/05/2025")), 1_748_451_600_000);
        assert_eq!(parse_chapter_date(Some("10/08/2026")), 1_786_294_800_000);
    }

    #[test]
    fn falls_back_to_short_year_format() {
        assert_eq!(parse_chapter_date(Some("29/05/25")), 1_748_451_600_000);
        assert_eq!(parse_chapter_date(Some("not-a-date")), 0);
        assert_eq!(parse_chapter_date(None), 0);
    }

    #[test]
    fn extracts_date_from_medam_meta() {
        assert_eq!(
            parse_medam_chapter_date("123 views • 29/05/25"),
            1_748_451_600_000
        );
        assert_eq!(parse_medam_chapter_date("no date here"), 0);
    }
}
