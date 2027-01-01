use chrono::{FixedOffset, NaiveDateTime, TimeZone};

const HOST_OFFSET_SECONDS: i32 = 7 * 3600;
const DATE_FORMATS: &[&str] = &["%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M:%S%.f"];

pub(crate) fn parse_date(raw: &str) -> i64 {
    let raw = raw.trim();
    if raw.is_empty() {
        return 0;
    }
    let Some(naive) = DATE_FORMATS
        .iter()
        .find_map(|format| NaiveDateTime::parse_from_str(raw, format).ok())
    else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(HOST_OFFSET_SECONDS) else {
        return 0;
    };
    zone.from_local_datetime(&naive)
        .earliest()
        .map_or(0, |value| value.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::parse_date;

    #[test]
    fn reads_the_local_post_date() {
        assert_eq!(parse_date("2026-12-06T18:59:00"), 1_796_558_340_000);
        assert_eq!(parse_date("1970-01-01T07:00:00"), 0);
        assert_eq!(parse_date("2026-12-06T18:59:00.500"), 1_796_558_340_500);
    }

    #[test]
    fn rejects_broken_dates() {
        assert_eq!(parse_date(""), 0);
        assert_eq!(parse_date("2026-12-06"), 0);
        assert_eq!(parse_date("yesterday"), 0);
    }
}
