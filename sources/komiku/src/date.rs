use chrono::{Datelike, Duration, FixedOffset, Local, Months, NaiveDate, TimeZone};

const JAKARTA_OFFSET_SECONDS: i32 = 7 * 3600;

fn jakarta() -> Option<FixedOffset> {
    FixedOffset::east_opt(JAKARTA_OFFSET_SECONDS)
}

pub(crate) fn parse_absolute_date(raw: &str) -> i64 {
    NaiveDate::parse_from_str(raw.trim(), "%d/%m/%Y")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| jakarta().and_then(|tz| tz.from_local_datetime(&naive).single()))
        .map_or(0, |dt| dt.timestamp_millis())
}

pub(crate) fn parse_relative_date(raw: &str, now_ms: i64) -> i64 {
    let head = raw.split(" lalu").next().unwrap_or(raw).trim();
    let mut parts = head.split(' ');
    let Some(Ok(amount)) = parts.next().map(str::parse::<i64>) else {
        return 0;
    };
    let Some(unit) = parts.next() else {
        return 0;
    };
    let Some(now) = Local.timestamp_millis_opt(now_ms).single() else {
        return 0;
    };
    match unit {
        "detik" => (now - Duration::seconds(amount)).timestamp_millis(),
        "menit" => (now - Duration::minutes(amount)).timestamp_millis(),
        "jam" => (now - Duration::hours(amount)).timestamp_millis(),
        "hari" => (now - Duration::days(amount)).timestamp_millis(),
        "minggu" => (now - Duration::days(amount * 7)).timestamp_millis(),
        "bulan" => u32::try_from(amount)
            .ok()
            .and_then(|months| now.checked_sub_months(Months::new(months)))
            .map_or(0, |dt| dt.timestamp_millis()),
        "tahun" => i32::try_from(amount)
            .ok()
            .and_then(|years| now.with_year(now.year() - years))
            .map_or(0, |dt| dt.timestamp_millis()),
        _ => now.timestamp_millis(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_dates_are_midnight_in_jakarta() {
        let expected = FixedOffset::east_opt(JAKARTA_OFFSET_SECONDS)
            .unwrap()
            .with_ymd_and_hms(2026, 12, 4, 0, 0, 0)
            .unwrap()
            .timestamp_millis();
        assert_eq!(parse_absolute_date("04/12/2026"), expected);
        assert_eq!(parse_absolute_date(" 04/12/2026 "), expected);
        assert_eq!(parse_absolute_date("not a date"), 0);
    }

    #[test]
    fn relative_dates_subtract_the_unit_before_lalu() {
        let now = 1_796_586_717_142;
        assert_eq!(
            parse_relative_date("3 hari lalu", now),
            now - Duration::days(3).num_milliseconds()
        );
        assert_eq!(
            parse_relative_date("2 jam lalu", now),
            now - Duration::hours(2).num_milliseconds()
        );
        assert_eq!(
            parse_relative_date("1 minggu lalu", now),
            now - Duration::days(7).num_milliseconds()
        );
    }

    #[test]
    fn relative_dates_need_an_amount_and_a_unit() {
        assert_eq!(parse_relative_date("kemarin", 1_796_586_717_142), 0);
        assert_eq!(parse_relative_date("hari lalu", 1_796_586_717_142), 0);
    }
}
