use chrono::{DateTime, FixedOffset};

pub(crate) fn parse_instant(value: Option<&str>) -> i64 {
    value
        .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
        .map_or(0, |date| date.timestamp_millis())
}

pub(crate) fn format_unlock_date(value: &str) -> Option<String> {
    let date = DateTime::parse_from_rfc3339(value).ok()?;
    let zone = FixedOffset::east_opt(7 * 3600)?;
    Some(date.with_timezone(&zone).format("%d/%m").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_an_instant_with_millis() {
        assert_eq!(
            parse_instant(Some("2026-09-18T11:43:55.548Z")),
            1_789_731_835_548
        );
    }

    #[test]
    fn formats_unlock_dates_in_vietnam_time() {
        assert_eq!(
            format_unlock_date("2026-09-18T18:30:00Z").as_deref(),
            Some("19/09")
        );
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(parse_instant(Some("soon")), 0);
        assert_eq!(format_unlock_date("soon"), None);
    }
}
