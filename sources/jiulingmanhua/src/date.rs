use chrono::{FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};

const SHANGHAI_OFFSET_SECONDS: i32 = 8 * 3600;

fn naive(text: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M"))
        .or_else(|_| {
            NaiveDate::parse_from_str(text, "%Y-%m-%d").map(|date| date.and_time(NaiveTime::MIN))
        })
        .ok()
}

pub(crate) fn parse_upload(text: &str) -> i64 {
    FixedOffset::east_opt(SHANGHAI_OFFSET_SECONDS)
        .and_then(|zone| {
            naive(text.trim()).and_then(|local| zone.from_local_datetime(&local).single())
        })
        .map_or(0, |moment| moment.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::parse_upload;

    #[test]
    fn uploads_are_shanghai_local_time() {
        assert_eq!(parse_upload("2022-07-25 10:31"), 1_658_716_260_000);
        assert_eq!(parse_upload("bad"), 0);
    }
}
