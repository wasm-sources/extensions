const HOST_OFFSET_MS: i64 = 7 * 3_600_000;

pub fn parse_start_of_day(raw: Option<&str>) -> i64 {
    let Some(text) = raw else {
        return 0;
    };
    let mut fields = text.trim().split('/');
    let (Some(month), Some(day), Some(year), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return 0;
    };
    let (Ok(month), Ok(day), Ok(year)) = (
        month.parse::<i64>(),
        day.parse::<i64>(),
        year.parse::<i64>(),
    ) else {
        return 0;
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || year > 99 {
        return 0;
    }
    days_from_civil(2000 + year, month, day) * 86_400_000 - HOST_OFFSET_MS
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
    fn parses_the_reduced_year_in_the_sites_zone() {
        assert_eq!(parse_start_of_day(Some("11/25/26")), 1_795_539_600_000);
        assert_eq!(parse_start_of_day(Some("7/8/20")), 1_594_141_200_000);
        assert_eq!(parse_start_of_day(Some("01/01/00")), 946_659_600_000);
    }

    #[test]
    fn rejects_malformed_dates() {
        assert_eq!(parse_start_of_day(None), 0);
        assert_eq!(parse_start_of_day(Some("11/25/2026")), 0);
        assert_eq!(parse_start_of_day(Some("13/25/26")), 0);
        assert_eq!(parse_start_of_day(Some("11/25")), 0);
        assert_eq!(parse_start_of_day(Some("a/b/c")), 0);
    }
}
