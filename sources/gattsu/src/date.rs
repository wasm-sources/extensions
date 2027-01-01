use chrono::{Local, NaiveDate, TimeZone};

pub(crate) fn parse_published_date(raw: &str) -> i64 {
    let date_part = raw.split('T').next().unwrap_or(raw);
    NaiveDate::parse_from_str(date_part, "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso_date_prefix_to_local_midnight() -> Result<(), Box<dyn std::error::Error>> {
        let local = Local
            .with_ymd_and_hms(2026, 12, 4, 0, 0, 0)
            .earliest()
            .ok_or("local midnight exists")?;
        assert_eq!(
            parse_published_date("2026-12-04T23:00:13+00:00"),
            local.timestamp_millis()
        );
        assert_eq!(parse_published_date("2026-12-04"), local.timestamp_millis());
        Ok(())
    }

    #[test]
    fn returns_zero_for_invalid_or_empty_dates() {
        assert_eq!(parse_published_date(""), 0);
        assert_eq!(parse_published_date("not-a-date"), 0);
        assert_eq!(parse_published_date("2026-13-40T00:00:00Z"), 0);
    }
}
