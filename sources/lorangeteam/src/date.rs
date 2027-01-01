use std::sync::LazyLock;

use regex::Regex;

static RELATIVE_DATE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([0-9]+) (second|minute|hour|day|week|month|year)s? ago$").ok());

const SECOND: i64 = 1_000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

pub(crate) fn parse_relative_date(text: Option<&str>, now_ms: i64) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    let Some(regex) = RELATIVE_DATE.as_ref() else {
        return 0;
    };
    let Some(captures) = regex.captures(text) else {
        return 0;
    };
    let Ok(amount) = captures[1].parse::<i64>() else {
        return 0;
    };
    let unit = match &captures[2] {
        "second" => SECOND,
        "minute" => MINUTE,
        "hour" => HOUR,
        "day" => DAY,
        "week" => 7 * DAY,
        "month" => 30 * DAY,
        _ => 365 * DAY,
    };
    now_ms - amount * unit
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    #[test]
    fn parses_every_unit_the_site_uses() {
        assert_eq!(parse_relative_date(Some("1 second ago"), NOW), NOW - 1_000);
        assert_eq!(
            parse_relative_date(Some("2 minutes ago"), NOW),
            NOW - 120_000
        );
        assert_eq!(
            parse_relative_date(Some("3 hours ago"), NOW),
            NOW - 10_800_000
        );
        assert_eq!(
            parse_relative_date(Some("4 days ago"), NOW),
            NOW - 345_600_000
        );
        assert_eq!(
            parse_relative_date(Some("5 weeks ago"), NOW),
            NOW - 3_024_000_000
        );
        assert_eq!(
            parse_relative_date(Some("6 months ago"), NOW),
            NOW - 15_552_000_000
        );
        assert_eq!(
            parse_relative_date(Some("1 year ago"), NOW),
            NOW - 31_536_000_000
        );
    }

    #[test]
    fn rejects_anything_that_is_not_the_whole_pattern() {
        assert_eq!(parse_relative_date(None, NOW), 0);
        assert_eq!(parse_relative_date(Some(""), NOW), 0);
        assert_eq!(parse_relative_date(Some("1 year"), NOW), 0);
        assert_eq!(parse_relative_date(Some("Posted: 1 year ago"), NOW), 0);
        assert_eq!(parse_relative_date(Some("1 decade ago"), NOW), 0);
        assert_eq!(parse_relative_date(Some("a year ago"), NOW), 0);
    }
}
