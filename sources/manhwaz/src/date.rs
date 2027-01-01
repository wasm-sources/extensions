use chrono::{DateTime, Duration, Months};

pub(crate) fn parse_relative_date(date: &str, now_ms: i64) -> i64 {
    let Some((prefix, _)) = date.rsplit_once(' ') else {
        return 0;
    };
    let Some((value_str, unit)) = prefix.split_once(' ') else {
        return 0;
    };
    let Ok(value) = value_str.parse::<i64>() else {
        return 0;
    };
    let Some(now) = DateTime::from_timestamp_millis(now_ms) else {
        return 0;
    };

    let adjusted = match unit {
        "second" | "seconds" | "giây" => now.checked_sub_signed(Duration::seconds(value)),
        "minute" | "minutes" | "phút" => now.checked_sub_signed(Duration::minutes(value)),
        "hour" | "hours" | "giờ" => now.checked_sub_signed(Duration::hours(value)),
        "day" | "days" | "ngày" => now.checked_sub_signed(Duration::days(value)),
        "week" | "weeks" | "tuần" => now.checked_sub_signed(Duration::weeks(value)),
        "month" | "months" | "tháng" => u32::try_from(value)
            .ok()
            .and_then(|months| now.checked_sub_months(Months::new(months))),
        "year" | "years" | "năm" => u32::try_from(value)
            .ok()
            .and_then(|years| years.checked_mul(12))
            .and_then(|months| now.checked_sub_months(Months::new(months))),
        _ => return 0,
    };

    adjusted.map_or(0, |dt| dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vietnamese_and_english_relative_dates() {
        let now = 1_796_549_450_956;
        assert_eq!(parse_relative_date("15 giờ trước", now), 1_796_495_450_956);
        assert_eq!(
            parse_relative_date("2 days ago", now),
            now - 2 * 86_400 * 1_000
        );
        assert_eq!(
            parse_relative_date("1 tuần trước", now),
            now - 7 * 86_400_000
        );
        assert_eq!(parse_relative_date("unknown text", now), 0);
    }

    #[test]
    fn subtracts_calendar_months_and_years() {
        let march_15 = DateTime::parse_from_rfc3339("2025-03-15T12:00:00Z")
            .unwrap()
            .timestamp_millis();
        let feb_15 = DateTime::parse_from_rfc3339("2025-02-15T12:00:00Z")
            .unwrap()
            .timestamp_millis();
        let prev_year = DateTime::parse_from_rfc3339("2024-03-15T12:00:00Z")
            .unwrap()
            .timestamp_millis();
        assert_eq!(parse_relative_date("1 tháng trước", march_15), feb_15);
        assert_eq!(parse_relative_date("1 year ago", march_15), prev_year);
    }
}
