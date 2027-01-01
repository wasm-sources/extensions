use std::sync::LazyLock;

use regex::Regex;

static TIME_AGO: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([0-9]+)(mo|y|w|d|h|m) ago$").ok());

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

const UNITS: &[(&str, i64); 6] = &[
    ("y", 365 * DAY),
    ("mo", 30 * DAY),
    ("w", 7 * DAY),
    ("d", DAY),
    ("h", HOUR),
    ("m", MINUTE),
];

#[must_use]
pub(crate) fn parse_time_ago(raw: &str, now_ms: i64) -> i64 {
    if raw == "just now" {
        return now_ms;
    }
    let Some(regex) = TIME_AGO.as_ref() else {
        return 0;
    };
    let Some(captures) = regex.captures(raw) else {
        return 0;
    };
    let Some(unit_name) = captures.get(2).map(|found| found.as_str()) else {
        return 0;
    };
    let Some(index) = UNITS.iter().position(|(name, _)| *name == unit_name) else {
        return 0;
    };
    let Ok(count) = captures
        .get(1)
        .map_or("", |found| found.as_str())
        .parse::<i64>()
    else {
        return 0;
    };
    let unit = UNITS.get(index).unwrap_or(&UNITS[0]).1;
    let upper = std::cmp::min(
        unit.saturating_mul(count + 1),
        UNITS
            .get(index.wrapping_sub(1))
            .map_or(i64::MAX, |(_, span)| *span),
    );
    now_ms - (unit.saturating_mul(count).saturating_add(upper)) / 2
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_613_338_826;

    #[test]
    fn averages_the_open_ended_range() {
        assert_eq!(parse_time_ago("20h ago", NOW), NOW - 20 * HOUR - HOUR / 2);
        assert_eq!(parse_time_ago("2w ago", NOW), NOW - 17 * DAY - 12 * HOUR);
        assert_eq!(parse_time_ago("4w ago", NOW), NOW - 29 * DAY);
        assert_eq!(
            parse_time_ago("1y ago", NOW),
            NOW - 365 * DAY - 182 * DAY - 12 * HOUR
        );
    }

    #[test]
    fn keeps_the_exact_time_of_just_now() {
        assert_eq!(parse_time_ago("just now", NOW), NOW);
    }

    #[test]
    fn rejects_other_labels() {
        assert_eq!(parse_time_ago("", NOW), 0);
        assert_eq!(parse_time_ago("yesterday", NOW), 0);
        assert_eq!(parse_time_ago("2w ago!", NOW), 0);
    }
}
