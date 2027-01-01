use std::fmt::Write as _;

use chrono::{Datelike, LocalResult, NaiveDateTime, TimeZone, Timelike, Utc};

const WP_DATE: &str = "%Y-%m-%dT%H:%M:%S";

pub(crate) fn parse_wp_date(raw: &str) -> i64 {
    NaiveDateTime::parse_from_str(raw, WP_DATE).map_or(0, |moment| {
        match Utc.from_local_datetime(&moment) {
            LocalResult::Single(instant) => instant.timestamp_millis(),
            LocalResult::Ambiguous(..) | LocalResult::None => 0,
        }
    })
}
pub(crate) fn format_wp_date(epoch_millis: i64) -> String {
    let Some(moment) = Utc.timestamp_millis_opt(epoch_millis).single() else {
        return String::new();
    };
    let mut out = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}",
        moment.year(),
        moment.month(),
        moment.day(),
        moment.hour(),
        moment.minute()
    );
    if moment.second() != 0 {
        let _formatted = write!(out, ":{:02}", moment.second());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wordpress_dates_as_utc() {
        assert_eq!(parse_wp_date("2025-08-08T22:07:51"), 1_754_690_871_000);
        assert_eq!(parse_wp_date("2021-07-23T04:48:41"), 1_627_015_721_000);
        assert_eq!(parse_wp_date("not a date"), 0);
    }

    #[test]
    fn formats_dates_dropping_zero_seconds() {
        assert_eq!(
            format_wp_date(1_754_690_871_000 - 1_000),
            "2025-08-08T22:07:50"
        );
        assert_eq!(format_wp_date(1_627_015_680_000), "2021-07-23T04:48");
    }
}
