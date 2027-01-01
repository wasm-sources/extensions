use chrono::{NaiveDate, TimeZone, Utc};

const MONTHS: &[&str] = &[
    "enero",
    "febrero",
    "marzo",
    "abril",
    "mayo",
    "junio",
    "julio",
    "agosto",
    "septiembre",
    "octubre",
    "noviembre",
    "diciembre",
];

pub(crate) fn parse_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    let Some((day, rest)) = raw.trim().split_once(' ') else {
        return 0;
    };
    let Some((month, rest)) = rest
        .split_once(',')
        .map(|(month, year)| (month.trim(), year.trim()))
    else {
        return 0;
    };
    let (Ok(day), Ok(year), Some(month)) = (
        day.parse::<u32>(),
        rest.parse::<i32>(),
        MONTHS.iter().position(|name| *name == month),
    ) else {
        return 0;
    };
    let Some(date) = NaiveDate::from_ymd_opt(year, u32::try_from(month).unwrap_or(0) + 1, day)
    else {
        return 0;
    };
    Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0).unwrap_or_default())
        .timestamp_millis()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lowercase_spanish_dates() {
        let expected = NaiveDate::from_ymd_opt(2026, 12, 2)
            .map(|date| {
                Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0).unwrap_or_default())
                    .timestamp_millis()
            })
            .unwrap();
        assert_eq!(parse_date(Some("2 diciembre, 2026")), expected);
        assert_eq!(parse_date(Some("1 Septiembre, 2026")), 0);
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("not a date")), 0);
    }
}
