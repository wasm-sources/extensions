use chrono::{NaiveDate, TimeZone, Utc};

const EN_MONTHS: &[&str] = &[
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const PT_MONTHS: &[&str] = &[
    "jan", "fev", "mar", "abr", "mai", "jun", "jul", "ago", "set", "out", "nov", "dez",
];

fn month_number(token: &str, months: &[&str]) -> Option<u32> {
    let token = token.trim_end_matches('.').to_lowercase();
    months
        .iter()
        .position(|month| *month == token)
        .map(|index| u32::try_from(index + 1).unwrap_or(1))
}

pub(crate) fn parse_date(raw: Option<&str>, lang: &str) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    let parts: Vec<&str> = raw.split_whitespace().collect();
    let [day, month, year] = parts.as_slice() else {
        return 0;
    };
    let Ok(day) = day.parse::<u32>() else {
        return 0;
    };
    let months = if lang == "en" { EN_MONTHS } else { PT_MONTHS };
    let Some(month) = month_number(month, months) else {
        return 0;
    };
    let Ok(year) = year.parse::<i32>() else {
        return 0;
    };
    let Some(midnight) =
        NaiveDate::from_ymd_opt(year, month, day).and_then(|date| date.and_hms_opt(0, 0, 0))
    else {
        return 0;
    };
    Utc.from_utc_datetime(&midnight).timestamp_millis() + 3 * 3_600_000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_site_dates_in_sao_paulo_time() {
        assert_eq!(parse_date(Some("04 Apr 2025"), "en"), 1_743_735_600_000);
        assert_eq!(parse_date(Some("04 abr 2025"), "pt-BR"), 1_743_735_600_000);
        assert_eq!(parse_date(Some("1 dez 2024"), "pt-BR"), 1_733_022_000_000);
    }

    #[test]
    fn rejects_unknown_dates() {
        assert_eq!(parse_date(None, "en"), 0);
        assert_eq!(parse_date(Some(""), "en"), 0);
        assert_eq!(parse_date(Some("yesterday"), "en"), 0);
        assert_eq!(parse_date(Some("4 Xxx 2025"), "en"), 0);
    }
}
