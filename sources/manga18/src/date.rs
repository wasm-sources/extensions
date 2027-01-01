use chrono::{Local, NaiveDate, TimeZone};

pub(crate) fn parse_date(raw: Option<&str>) -> i64 {
    raw.and_then(|text| NaiveDate::parse_from_str(text, "%d-%m-%Y").ok())
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dd_mm_yyyy_to_local_midnight() -> Result<(), Box<dyn std::error::Error>> {
        let local = Local
            .with_ymd_and_hms(2025, 6, 25, 0, 0, 0)
            .earliest()
            .ok_or("local midnight exists")?;
        assert_eq!(parse_date(Some("25-06-2025")), local.timestamp_millis());
        Ok(())
    }

    #[test]
    fn rejects_invalid_dates() {
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("")), 0);
        assert_eq!(parse_date(Some("2025-06-25")), 0);
        assert_eq!(parse_date(Some("not a date")), 0);
    }
}
