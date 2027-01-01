use std::sync::LazyLock;

use chrono::{FixedOffset, NaiveDate, TimeZone};
use regex::Regex;

const HOST_OFFSET_SECONDS: i32 = 7 * 3600;
const DATE_FORMAT: &str = "%Y/%m/%d";

static DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[0-9]{4}/[0-9]{2}/[0-9]{2}").ok());

pub(crate) fn date_from_url(url: &str) -> i64 {
    let Some(raw) = DATE_RE
        .as_ref()
        .and_then(|regex| regex.find(url))
        .map(|found| found.as_str())
    else {
        return 0;
    };
    parse_date(raw)
}

fn parse_date(raw: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(raw, DATE_FORMAT) else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(HOST_OFFSET_SECONDS) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|time| zone.from_local_datetime(&time).earliest())
        .map_or(0, |local| local.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::date_from_url;

    #[test]
    fn reads_the_posted_day_from_the_url() {
        assert_eq!(
            date_from_url("https://everia.club/2026/11/07/a-b/"),
            1_793_984_400_000
        );
        assert_eq!(date_from_url("https://everia.club/about/"), 0);
        assert_eq!(date_from_url("https://everia.club/2026/13/40/a-b/"), 0);
    }
}
