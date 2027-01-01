use chrono::{NaiveDate, TimeZone};
use chrono_tz::America::Los_Angeles;

pub(crate) fn parse_start_of_day(raw: Option<&str>) -> i64 {
    let Some(text) = raw.map(str::trim) else {
        return 0;
    };
    let Some((month_day, year)) = text.rsplit_once('/') else {
        return 0;
    };
    if year.len() != 2 || !year.bytes().all(|b| b.is_ascii_digit()) {
        return 0;
    }
    NaiveDate::parse_from_str(&format!("{month_day}/20{year}"), "%m/%d/%Y")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .and_then(|dt| Los_Angeles.from_local_datetime(&dt).earliest())
        .map_or(0, |dt| dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_reduced_year_in_the_sites_zone() {
        assert_eq!(parse_start_of_day(Some("11/25/26")), 1_795_593_600_000);
        assert_eq!(parse_start_of_day(Some("7/8/20")), 1_594_191_600_000);
        assert_eq!(parse_start_of_day(Some("01/01/00")), 946_713_600_000);
    }

    #[test]
    fn rejects_malformed_dates() {
        assert_eq!(parse_start_of_day(None), 0);
        assert_eq!(parse_start_of_day(Some("11/25/2026")), 0);
        assert_eq!(parse_start_of_day(Some("13/25/26")), 0);
        assert_eq!(parse_start_of_day(Some("11/25")), 0);
        assert_eq!(parse_start_of_day(Some("a/b/c")), 0);
    }
}
