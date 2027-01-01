use chrono::{NaiveDate, TimeZone, Utc};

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

const ARABIC_MONTHS: [&str; 12] = [
    "يناير",
    "فبراير",
    "مارس",
    "أبريل",
    "مايو",
    "يونيو",
    "يوليو",
    "أغسطس",
    "سبتمبر",
    "أكتوبر",
    "نوفمبر",
    "ديسمبر",
];

pub(crate) fn parse_date(raw: Option<&str>, locale: &str) -> i64 {
    let Some(date) = raw else {
        return 0;
    };
    let Some(parsed) = parse_local_date(date, locale) else {
        return 0;
    };
    parsed
        .and_hms_opt(0, 0, 0)
        .and_then(|naive| Utc.from_local_datetime(&naive).single())
        .map_or(0, |date| date.timestamp_millis())
}

fn parse_local_date(date: &str, locale: &str) -> Option<NaiveDate> {
    match locale {
        "en" => {
            let parts: Vec<&str> = date.split_whitespace().collect();
            if parts.len() == 3 {
                let day = parts.get(1)?.trim_end_matches(',');
                let month = month_number(parts.first()?, &MONTHS)?;
                return build(parts.get(2)?, month, day);
            }
            None
        }
        "ar" => {
            let parts: Vec<&str> = date.split_whitespace().collect();
            if parts.len() == 3 {
                let month = month_number(parts.get(1)?, &ARABIC_MONTHS)?;
                return build(parts.get(2)?, month, parts.first()?);
            }
            None
        }
        _ => None,
    }
}

fn build(year: &str, month: u32, day: &str) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(year.parse().ok()?, month, day.parse().ok()?)
}

fn month_number(name: &str, names: &[&str; 12]) -> Option<u32> {
    let lower = name.to_lowercase();
    names
        .iter()
        .position(|month| *month == lower)
        .and_then(|index| u32::try_from(index + 1).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_dates_start_the_day_in_the_site_zone() {
        assert_eq!(
            parse_date(Some("December 5, 2026"), "en"),
            1_796_428_800_000
        );
        assert_eq!(
            parse_date(Some("November 14, 2026"), "en"),
            1_794_614_400_000
        );
    }

    #[test]
    fn arabic_dates_use_the_arabic_months() {
        assert_eq!(parse_date(Some("05 ديسمبر 2026"), "ar"), 1_796_428_800_000);
    }

    #[test]
    fn unparsable_input_is_zero() {
        assert_eq!(parse_date(None, "en"), 0);
        assert_eq!(parse_date(Some("nope"), "en"), 0);
        assert_eq!(parse_date(Some("December 5, 2026"), "fr"), 0);
    }
}
