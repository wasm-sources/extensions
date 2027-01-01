use std::sync::LazyLock;

use chrono::{FixedOffset, NaiveDate, TimeZone};
use regex::Regex;

static RELATIVE_NUMBER: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"([0-9]+)").ok());

fn vietnam() -> Option<FixedOffset> {
    FixedOffset::east_opt(7 * 60 * 60)
}

pub(crate) fn parse_date(raw: Option<&str>, now_millis: i64) -> i64 {
    let Some(value) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return 0;
    };
    if let Some(start) = absolute_date(value) {
        return start;
    }
    let Some(amount) = RELATIVE_NUMBER
        .as_ref()
        .and_then(|re| re.captures(value))
        .and_then(|captures| captures.get(1))
        .and_then(|digits| digits.as_str().parse::<i64>().ok())
    else {
        return 0;
    };
    let millis = if value.contains("giây") {
        amount * 1_000
    } else if value.contains("phút") {
        amount * 60_000
    } else if value.contains("giờ") {
        amount * 3_600_000
    } else if value.contains("ngày") {
        amount * 86_400_000
    } else if value.contains("tuần") {
        amount * 7 * 86_400_000
    } else if value.contains("tháng") {
        amount * 30 * 86_400_000
    } else if value.contains("năm") {
        amount * 365 * 86_400_000
    } else {
        return 0;
    };
    now_millis - millis
}

fn absolute_date(value: &str) -> Option<i64> {
    let date = NaiveDate::parse_from_str(value, "%d/%m/%Y").ok()?;
    let zone = vietnam()?;
    date.and_hms_opt(0, 0, 0)
        .and_then(|midnight| zone.from_local_datetime(&midnight).earliest())
        .map(|instant| instant.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_day_month_year_in_vietnam_time() {
        assert_eq!(parse_date(Some("08/08/2026"), 0), 1_786_122_000_000);
        assert_eq!(parse_date(Some(" 3/8/2026 "), 0), 1_785_690_000_000);
    }

    #[test]
    fn falls_back_to_vietnamese_relative_units() {
        let now = 1_800_000_000_000;
        assert_eq!(parse_date(Some("2 ngày"), now), now - 2 * 86_400_000);
        assert_eq!(parse_date(Some("3 tuần"), now), now - 21 * 86_400_000);
        assert_eq!(parse_date(Some("2 giờ"), now), now - 2 * 3_600_000);
        assert_eq!(parse_date(Some("10 phút"), now), now - 10 * 60_000);
        assert_eq!(parse_date(Some("30 giây"), now), now - 30_000);
        assert_eq!(parse_date(Some("1 tháng"), now), now - 30 * 86_400_000);
        assert_eq!(parse_date(Some("1 năm"), now), now - 365 * 86_400_000);
        assert_eq!(parse_date(Some("lúc nào đó"), now), 0);
        assert_eq!(parse_date(None, now), 0);
    }
}
