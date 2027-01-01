use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, TimeZone};

const SITE_OFFSET_SECONDS: i32 = 7 * 3600;

fn site_zone() -> Option<FixedOffset> {
    FixedOffset::east_opt(SITE_OFFSET_SECONDS)
}

pub(crate) fn parse_api_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    if let Ok(instant) = DateTime::parse_from_rfc3339(raw) {
        let millis = instant.timestamp_millis();
        if millis > 0 {
            return millis;
        }
    }
    let Some(zone) = site_zone() else {
        return 0;
    };
    if let Ok(local) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S") {
        let millis = zone
            .from_local_datetime(&local)
            .single()
            .map_or(0, |dt| dt.timestamp_millis());
        if millis > 0 {
            return millis;
        }
    }
    NaiveDate::parse_from_str(raw, "%d/%m/%Y")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| zone.from_local_datetime(&naive).single())
        .map_or(0, |dt| dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> i64 {
        site_zone()
            .unwrap()
            .with_ymd_and_hms(year, month, day, hour, minute, second)
            .unwrap()
            .timestamp_millis()
    }

    #[test]
    fn local_date_times_are_read_in_site_time() {
        assert_eq!(
            parse_api_date(Some("2026-09-26 11:47:00")),
            at(2026, 9, 26, 11, 47, 0)
        );
    }

    #[test]
    fn local_dates_are_midnight_in_site_time() {
        assert_eq!(
            parse_api_date(Some("14/11/2025")),
            at(2025, 11, 14, 0, 0, 0)
        );
    }

    #[test]
    fn instants_keep_their_own_offset() {
        assert_eq!(
            parse_api_date(Some("2026-09-26T04:47:00Z")),
            at(2026, 9, 26, 11, 47, 0)
        );
    }

    #[test]
    fn unknown_formats_fall_back_to_zero() {
        assert_eq!(parse_api_date(None), 0);
        assert_eq!(parse_api_date(Some("2 days ago")), 0);
    }
}
