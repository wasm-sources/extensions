use chrono::{FixedOffset, NaiveDateTime, TimeZone};

const SHANGHAI_OFFSET_SECONDS: i32 = 8 * 3600;

pub(crate) fn parse_date_time(value: Option<&str>) -> i64 {
    let Some(value) = value else {
        return 0;
    };
    let Ok(naive) = NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(SHANGHAI_OFFSET_SECONDS) else {
        return 0;
    };
    offset
        .from_local_datetime(&naive)
        .earliest()
        .map_or(0, |date| date.timestamp_millis())
}

#[must_use]
pub(crate) fn group_digits(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if value < 0 {
        out.push('-');
    }
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dates_in_the_shanghai_zone() {
        assert_eq!(
            parse_date_time(Some("2026-11-22 17:31:15")),
            1_795_339_875_000
        );
        assert_eq!(
            parse_date_time(Some("2026-11-16 23:00:00")),
            1_794_841_200_000
        );
    }

    #[test]
    fn missing_dates_are_zero() {
        assert_eq!(parse_date_time(None), 0);
        assert_eq!(parse_date_time(Some("not a date")), 0);
    }

    #[test]
    fn groups_thousands_with_commas() {
        assert_eq!(group_digits(713_927), "713,927");
        assert_eq!(group_digits(7_616), "7,616");
        assert_eq!(group_digits(337), "337");
        assert_eq!(group_digits(0), "0");
    }
}
