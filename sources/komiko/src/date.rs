use chrono::{Datelike, NaiveDate, Weekday};

pub(crate) fn parse_paris_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(raw, "%d-%m-%Y") else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    let offset_ms = if is_paris_cest_at_midnight(date) {
        7_200_000
    } else {
        3_600_000
    };
    midnight.and_utc().timestamp_millis() - offset_ms
}

fn is_paris_cest_at_midnight(date: NaiveDate) -> bool {
    let year = date.year();
    let Some(march_switch) = last_sunday(year, 3) else {
        return false;
    };
    let Some(october_switch) = last_sunday(year, 10) else {
        return false;
    };
    date > march_switch && date <= october_switch
}

fn last_sunday(year: i32, month: u32) -> Option<NaiveDate> {
    let last_day = NaiveDate::from_ymd_opt(year, month, 31)?;
    let offset = match last_day.weekday() {
        Weekday::Sun => 0,
        Weekday::Mon => 1,
        Weekday::Tue => 2,
        Weekday::Wed => 3,
        Weekday::Thu => 4,
        Weekday::Fri => 5,
        Weekday::Sat => 6,
    };
    NaiveDate::from_ymd_opt(year, month, 31 - offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_summer_and_winter_paris_dates() {
        assert_eq!(parse_paris_date(Some("17-07-2026")), 1_784_239_200_000);
        assert_eq!(parse_paris_date(Some("04-12-2026")), 1_796_338_800_000);
    }

    #[test]
    fn handles_dst_transition_boundaries() {
        assert_eq!(parse_paris_date(Some("29-03-2026")), 1_774_738_800_000);
        assert_eq!(parse_paris_date(Some("30-03-2026")), 1_774_821_600_000);
        assert_eq!(parse_paris_date(Some("25-10-2026")), 1_792_879_200_000);
        assert_eq!(parse_paris_date(Some("26-10-2026")), 1_792_969_200_000);
    }

    #[test]
    fn returns_zero_on_missing_or_invalid_date() {
        assert_eq!(parse_paris_date(None), 0);
        assert_eq!(parse_paris_date(Some("")), 0);
        assert_eq!(parse_paris_date(Some("2026-07-17")), 0);
    }
}
