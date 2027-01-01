use chrono::{Local, NaiveDate, TimeZone};

const FRENCH_MONTHS: [&str; 12] = [
    "janvier",
    "février",
    "mars",
    "avril",
    "mai",
    "juin",
    "juillet",
    "août",
    "septembre",
    "octobre",
    "novembre",
    "décembre",
];

pub(crate) fn parse_french_date(text: &str) -> i64 {
    let parts: Vec<&str> = text.split_whitespace().collect();
    let [day, month, year] = parts.as_slice() else {
        return 0;
    };
    let Ok(day) = day.parse::<u32>() else {
        return 0;
    };
    let month = month.to_lowercase();
    let Some(month) = FRENCH_MONTHS
        .iter()
        .position(|name| *name == month)
        .and_then(|index| u32::try_from(index + 1).ok())
    else {
        return 0;
    };
    let Ok(year) = year.parse::<i32>() else {
        return 0;
    };
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use chrono::{Datelike, Timelike};

    use super::*;

    #[test]
    fn parses_french_dates_at_local_midnight() {
        let millis = parse_french_date("25 août 2021");
        let parsed = Local
            .timestamp_millis_opt(millis)
            .single()
            .map(|date| (date.year(), date.month(), date.day(), date.hour()));
        assert_eq!(parsed, Some((2021, 8, 25, 0)));
    }

    #[test]
    fn rejects_unknown_dates() {
        assert_eq!(parse_french_date("One-shot"), 0);
        assert_eq!(parse_french_date("32 janvier 2020"), 0);
    }
}
