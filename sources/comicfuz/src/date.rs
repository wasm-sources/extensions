use chrono::{Datelike, FixedOffset, NaiveDate, TimeZone, Weekday};

const HOST_OFFSET_SECONDS: i32 = 7 * 3600;

#[must_use]
pub fn parse_date(raw: &str) -> i64 {
    let mut parts = raw.trim().split('/');
    let (Some(year), Some(month), Some(day)) = (parts.next(), parts.next(), parts.next()) else {
        return 0;
    };
    let (Ok(year), Ok(month), Ok(day)) = (
        year.trim().parse::<i32>(),
        month.trim().parse::<u32>(),
        day.trim().parse::<u32>(),
    ) else {
        return 0;
    };
    let Some(midnight) =
        NaiveDate::from_ymd_opt(year, month, day).and_then(|date| date.and_hms_opt(0, 0, 0))
    else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(HOST_OFFSET_SECONDS) else {
        return 0;
    };
    zone.from_local_datetime(&midnight)
        .earliest()
        .map_or(0, |value| value.timestamp_millis())
}

#[must_use]
pub fn day_of_week(now_ms: i64) -> i64 {
    let Some(zone) = FixedOffset::east_opt(HOST_OFFSET_SECONDS) else {
        return 0;
    };
    let Some(local) = zone.timestamp_millis_opt(now_ms).single() else {
        return 0;
    };
    match local.weekday() {
        Weekday::Mon => 1,
        Weekday::Tue => 2,
        Weekday::Wed => 3,
        Weekday::Thu => 4,
        Weekday::Fri => 5,
        Weekday::Sat => 6,
        Weekday::Sun => 7,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_read_as_midnight_in_the_host_zone() {
        assert_eq!(parse_date("2019/12/15"), 1_576_342_800_000);
        assert_eq!(parse_date("2026/11/6"), 1_793_898_000_000);
        assert_eq!(parse_date("bogus"), 0);
        assert_eq!(parse_date("2019/12"), 0);
        assert_eq!(parse_date("2019/13/40"), 0);
    }

    #[test]
    fn the_day_of_the_week_comes_from_the_injected_clock() {
        assert_eq!(day_of_week(1_796_587_417_271), 1);
        assert_eq!(day_of_week(1_796_500_000_000), 7);
    }
}
