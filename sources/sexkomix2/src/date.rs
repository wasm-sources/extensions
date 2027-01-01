use chrono::{Local, NaiveDate, TimeZone};

pub(crate) fn parse_local_date(raw: Option<&str>) -> i64 {
    let Some(text) = raw.map(str::trim) else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(text, "%Y-%m-%d") else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_date_at_local_midnight() {
        let expected = Local
            .with_ymd_and_hms(2026, 7, 2, 0, 0, 0)
            .single()
            .map(|datetime| datetime.timestamp_millis());
        assert_eq!(parse_local_date(Some("2026-07-02")), expected.unwrap_or(0));
    }

    #[test]
    fn returns_zero_for_missing_or_invalid_dates() {
        assert_eq!(parse_local_date(None), 0);
        assert_eq!(parse_local_date(Some("not a date")), 0);
    }
}
