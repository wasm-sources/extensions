use chrono::{FixedOffset, NaiveDate, TimeZone};

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "mei", "jun", "jul", "agu", "sep", "okt", "nov", "des",
];

pub(crate) fn parse_date(value: Option<&str>) -> i64 {
    let Some(text) = value else {
        return 0;
    };
    let parts: Vec<&str> = text.split_whitespace().collect();
    let [day, month, year] = parts.as_slice() else {
        return 0;
    };
    parse_parts(day, month, year).unwrap_or(0)
}

fn parse_parts(day: &str, month: &str, year: &str) -> Option<i64> {
    if day.is_empty() || day.len() > 2 || !day.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if year.len() != 4 || !year.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let day = day.parse::<u32>().ok()?;
    let month = MONTHS
        .iter()
        .position(|name| name.eq_ignore_ascii_case(month))?;
    let year = year.parse::<i32>().ok()?;
    let date = NaiveDate::from_ymd_opt(year, u32::try_from(month + 1).ok()?, day)?;
    let jakarta = FixedOffset::east_opt(7 * 3600)?;
    let midnight = date.and_hms_opt(0, 0, 0)?;
    jakarta
        .from_local_datetime(&midnight)
        .single()
        .map(|datetime| datetime.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_indonesian_month_names() {
        assert_eq!(parse_date(Some("02 Feb 2026")), 1_769_965_200_000);
        assert_eq!(parse_date(Some("31 Des 2025")), 1_767_114_000_000);
        assert_eq!(parse_date(Some("1 Mei 2024")), 1_714_496_400_000);
    }

    #[test]
    fn month_names_are_case_insensitive() {
        assert_eq!(parse_date(Some("02 feb 2026")), 1_769_965_200_000);
        assert_eq!(parse_date(Some("02 FEB 2026")), 1_769_965_200_000);
    }

    #[test]
    fn invalid_input_is_zero() {
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("")), 0);
        assert_eq!(parse_date(Some("2 Feb")), 0);
        assert_eq!(parse_date(Some("2 Foo 2026")), 0);
        assert_eq!(parse_date(Some("2026-02-02")), 0);
        assert_eq!(parse_date(Some("31 Feb 2026")), 0);
        assert_eq!(parse_date(Some("02 Feb 26")), 0);
    }
}
