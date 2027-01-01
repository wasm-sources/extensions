use chrono::{Local, NaiveDate, TimeZone};

pub(crate) fn parse_date(raw: Option<&str>) -> i64 {
    raw.and_then(parse_ymd)
        .and_then(|(year, month, day)| NaiveDate::from_ymd_opt(year, month, day))
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn parse_ymd(text: &str) -> Option<(i32, u32, u32)> {
    let mut parts = text.split('/');
    let year_str = parts.next()?;
    let month_str = parts.next()?;
    let day_str = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if year_str.len() != 4 || !year_str.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if !(1..=2).contains(&month_str.len()) || !month_str.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if !(1..=2).contains(&day_str.len()) || !day_str.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((
        year_str.parse().ok()?,
        month_str.parse().ok()?,
        day_str.parse().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_yyyy_m_d() {
        assert_eq!(parse_ymd("2026/07/21"), Some((2026, 7, 21)));
        assert_eq!(parse_ymd("2026/7/5"), Some((2026, 7, 5)));
        assert_eq!(parse_ymd("2024/9/24"), Some((2024, 9, 24)));
    }

    #[test]
    fn rejects_invalid_dates() {
        assert_eq!(parse_ymd("2026-07-21"), None);
        assert_eq!(parse_ymd("26/07/21"), None);
        assert_eq!(parse_ymd("2026/007/21"), None);
        assert_eq!(parse_ymd("2026/07/21/01"), None);
        assert_eq!(parse_ymd(""), None);
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("2026/13/01")), 0);
    }

    #[test]
    fn resolves_to_local_midnight() -> Result<(), Box<dyn std::error::Error>> {
        let local = Local
            .with_ymd_and_hms(2026, 7, 21, 0, 0, 0)
            .earliest()
            .ok_or("local midnight exists")?;
        assert_eq!(parse_date(Some("2026/07/21")), local.timestamp_millis());
        Ok(())
    }
}
