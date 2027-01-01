const CHINA_OFFSET_SECONDS: i64 = 8 * 3600;

pub(crate) fn parse_iso_local_date(text: &str) -> i64 {
    let mut parts = text.split('-');
    let (Some(year), Some(month), Some(day)) = (parts.next(), parts.next(), parts.next()) else {
        return 0;
    };
    if parts.next().is_some() {
        return 0;
    }
    let (Ok(year), Ok(month), Ok(day)) = (
        year.parse::<i64>(),
        month.parse::<u32>(),
        day.parse::<u32>(),
    ) else {
        return 0;
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || !(1..=999_999).contains(&year) {
        return 0;
    }
    let days = days_from_civil(year, month, day);
    (days * 86_400 - CHINA_OFFSET_SECONDS) * 1000
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day = i64::from(day);
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dates_at_the_start_of_the_day_in_china() {
        assert_eq!(parse_iso_local_date("1970-01-01"), -28_800_000);
        assert_eq!(parse_iso_local_date("2019-01-05"), 1_546_617_600_000);
        assert_eq!(parse_iso_local_date("2026-11-12"), 1_794_412_800_000);
        assert_eq!(parse_iso_local_date("2024-02-29"), 1_709_136_000_000);
    }

    #[test]
    fn unparsable_dates_become_zero() {
        assert_eq!(parse_iso_local_date(""), 0);
        assert_eq!(parse_iso_local_date("2019-13-05"), 0);
        assert_eq!(parse_iso_local_date("2019-01"), 0);
        assert_eq!(parse_iso_local_date("2019-01-05T10:00:00"), 0);
        assert_eq!(parse_iso_local_date("2019-01-x5"), 0);
    }
}
