const JST_OFFSET_MS: i64 = 9 * 3_600_000;

pub(crate) fn parse_date(raw: Option<&str>) -> i64 {
    let Some(text) = raw else {
        return 0;
    };
    let mut fields = text.trim().split('/');
    let (Some(year), Some(month), Some(day), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return 0;
    };
    let (Ok(year), Ok(month), Ok(day)) = (
        year.parse::<i64>(),
        month.parse::<i64>(),
        day.parse::<i64>(),
    ) else {
        return 0;
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return 0;
    }
    days_from_civil(year, month, day) * 86_400_000 - JST_OFFSET_MS
}

pub(crate) fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = (month + 9) % 12;
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

pub(crate) fn jst_day_index(now_ms: i64) -> usize {
    let jst_days = (now_ms + JST_OFFSET_MS).div_euclid(86_400_000);
    usize::try_from((jst_days + 3).rem_euclid(7)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_jst_midnight() {
        assert_eq!(parse_date(Some("2023/05/15")), 1_684_076_400_000);
        assert_eq!(parse_date(Some("2025/12/21")), 1_766_242_800_000);
    }

    #[test]
    fn rejects_malformed_dates() {
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("2023-05-15")), 0);
        assert_eq!(parse_date(Some("2023/13/15")), 0);
        assert_eq!(parse_date(Some("2023/05")), 0);
    }

    #[test]
    fn monday_in_tokyo_is_index_zero() {
        assert_eq!(jst_day_index(1_796_606_079_033), 0);
        assert_eq!(jst_day_index(1_796_606_079_033 + 86_400_000), 1);
    }
}
