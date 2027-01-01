use chrono::{Local, NaiveDate, TimeZone};

const ITALIAN_MONTHS: [&str; 12] = [
    "gennaio",
    "febbraio",
    "marzo",
    "aprile",
    "maggio",
    "giugno",
    "luglio",
    "agosto",
    "settembre",
    "ottobre",
    "novembre",
    "dicembre",
];

pub(crate) fn parse_chapter_date(raw: Option<&str>) -> i64 {
    raw.and_then(parse_fields)
        .and_then(|(year, month, day)| NaiveDate::from_ymd_opt(year, month, day))
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn parse_fields(text: &str) -> Option<(i32, u32, u32)> {
    let mut parts = text.split(' ');
    let day_str = parts.next()?;
    let month_str = parts.next()?;
    let year_str = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if !(1..=2).contains(&day_str.len()) || !day_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if year_str.len() != 4 || !year_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let day = day_str.parse().ok()?;
    let month = month_index(month_str)?;
    let year = year_str.parse().ok()?;
    Some((year, month, day))
}

fn month_index(name: &str) -> Option<u32> {
    let lower = name.to_lowercase();
    ITALIAN_MONTHS
        .iter()
        .position(|month| *month == lower)
        .and_then(|index| u32::try_from(index + 1).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_italian_dates_case_insensitively() {
        assert_eq!(parse_fields("3 Dicembre 2026"), Some((2026, 12, 3)));
        assert_eq!(parse_fields("03 dicembre 2026"), Some((2026, 12, 3)));
        assert_eq!(parse_fields("15 GENNAIO 2025"), Some((2025, 1, 15)));
        assert_eq!(parse_fields("28 febbraio 2024"), Some((2024, 2, 28)));
        assert_eq!(parse_fields("1 luglio 2023"), Some((2023, 7, 1)));
    }

    #[test]
    fn rejects_invalid_dates() {
        assert_eq!(parse_fields(""), None);
        assert_eq!(parse_fields("3 December 2026"), None);
        assert_eq!(parse_fields("3 Dicembre 26"), None);
        assert_eq!(parse_fields("3 Dicembre 2026 extra"), None);
        assert_eq!(parse_chapter_date(None), 0);
        assert_eq!(parse_chapter_date(Some("31 febbraio 2026")), 0);
    }

    #[test]
    fn resolves_to_local_midnight() -> Result<(), Box<dyn std::error::Error>> {
        let local = Local
            .with_ymd_and_hms(2026, 12, 3, 0, 0, 0)
            .earliest()
            .ok_or("local midnight exists")?;
        assert_eq!(
            parse_chapter_date(Some("3 Dicembre 2026")),
            local.timestamp_millis()
        );
        Ok(())
    }
}
