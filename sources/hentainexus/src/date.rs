const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

const MILLIS_PER_DAY: i64 = 86_400_000;

pub(crate) fn parse_day_start_ms(raw: Option<&str>) -> i64 {
    let Some(text) = raw else {
        return 0;
    };
    let mut parts = text.split_whitespace();
    let (Some(day), Some(month), Some(year), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return 0;
    };
    let Ok(day) = day.parse::<i64>() else {
        return 0;
    };
    let Some(month) = MONTHS
        .iter()
        .position(|name| name.eq_ignore_ascii_case(month))
    else {
        return 0;
    };
    let Ok(year) = year.parse::<i64>() else {
        return 0;
    };
    if !(1..=31).contains(&day) {
        return 0;
    }
    days_from_civil(year, i64::try_from(month).unwrap_or_default() + 1, day) * MILLIS_PER_DAY
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = (month + 9) % 12;
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_published_date_as_utc_midnight() {
        assert_eq!(
            parse_day_start_ms(Some("17 January 2026")),
            1_768_608_000_000
        );
        assert_eq!(parse_day_start_ms(Some("1 March 2024")), 1_709_251_200_000);
    }

    #[test]
    fn rejects_missing_or_malformed_dates() {
        assert_eq!(parse_day_start_ms(None), 0);
        assert_eq!(parse_day_start_ms(Some("")), 0);
        assert_eq!(parse_day_start_ms(Some("17 Foo 2026")), 0);
        assert_eq!(parse_day_start_ms(Some("17 January")), 0);
        assert_eq!(parse_day_start_ms(Some("0 January 2026")), 0);
        assert_eq!(parse_day_start_ms(Some("17 January 2026 extra")), 0);
    }
}
