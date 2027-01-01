use chrono::{Local, NaiveDate, TimeZone};

pub(crate) fn parse_date(raw: Option<&str>) -> i64 {
    let Some(value) = raw else {
        return 0;
    };
    let Some(naive) = NaiveDate::parse_from_str(value, "%Y/%m/%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
    else {
        return 0;
    };
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_upload_date_at_local_midnight() {
        let parsed = parse_date(Some("2026/11/30"));
        assert!(parsed > 0);
        let date = Local.timestamp_millis_opt(parsed).unwrap();
        assert_eq!(
            date.date_naive(),
            NaiveDate::from_ymd_opt(2026, 11, 30).unwrap()
        );
        assert_eq!(date.time(), chrono::NaiveTime::MIN);
    }

    #[test]
    fn rejects_missing_or_invalid_dates() {
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("2026-11-30")), 0);
    }
}
