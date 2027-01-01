use chrono::TimeZone;

const CHINA_OFFSET_SECONDS: i32 = 8 * 60 * 60;

pub(crate) fn parse_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    let Ok(date) = chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d") else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    let Some(zone) = chrono::FixedOffset::east_opt(CHINA_OFFSET_SECONDS) else {
        return 0;
    };
    zone.from_local_datetime(&midnight)
        .earliest()
        .map_or(0, |moment| moment.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_midnight_in_china() {
        assert_eq!(parse_date(Some("2026-11-12")), 1_794_412_800_000);
    }

    #[test]
    fn invalid_dates_are_zero() {
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("2026-11-12T00:00:00")), 0);
    }
}
