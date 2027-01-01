use chrono::{Local, NaiveDate, TimeZone};

const EN_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

const EN_FULL: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

const ID_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des",
];

const ID_FULL: [&str; 12] = [
    "Januari",
    "Februari",
    "Maret",
    "April",
    "Mei",
    "Juni",
    "Juli",
    "Agustus",
    "September",
    "Oktober",
    "November",
    "Desember",
];

const THAI_MONTHS: [(&str, &str); 12] = [
    ("มกราคม", "January"),
    ("กุมภาพันธ์", "February"),
    ("มีนาคม", "March"),
    ("เมษายน", "April"),
    ("พฤษภาคม", "May"),
    ("มิถุนายน", "June"),
    ("กรกฎาคม", "July"),
    ("สิงหาคม", "August"),
    ("กันยายน", "September"),
    ("ตุลาคม", "October"),
    ("พฤศจิกายน", "November"),
    ("ธันวาคม", "December"),
];

#[must_use]
pub(crate) fn parse_date(raw: &str, pattern: &str, locale: &str, thai_months: bool) -> i64 {
    let owned;
    let text = if thai_months {
        owned = replace_thai_months(raw);
        owned.as_str()
    } else {
        raw
    };
    parse_ymd(text, pattern, locale)
        .and_then(|(year, month, day)| NaiveDate::from_ymd_opt(year, month, day))
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |dt| dt.timestamp_millis())
}

fn replace_thai_months(raw: &str) -> String {
    let mut out = raw.to_owned();
    for (thai, english) in THAI_MONTHS {
        out = out.replace(thai, english);
    }
    out
}

fn parse_ymd(text: &str, pattern: &str, locale: &str) -> Option<(i32, u32, u32)> {
    match pattern {
        "MMM d, yyyy" => parse_month_day_year(text, short_months(locale), false),
        "MMMM d, yyyy" => parse_month_day_year(text, full_months(locale), false),
        "MMMM dd, yyyy" => parse_month_day_year(text, full_months(locale), true),
        "d MMMM yyyy" => parse_day_month_year(text, full_months(locale)),
        _ => None,
    }
}

fn short_months(locale: &str) -> &'static [&'static str; 12] {
    if locale.eq_ignore_ascii_case("id") {
        &ID_SHORT
    } else {
        &EN_SHORT
    }
}

fn full_months(locale: &str) -> &'static [&'static str; 12] {
    if locale.eq_ignore_ascii_case("id") {
        &ID_FULL
    } else {
        &EN_FULL
    }
}

fn parse_month_day_year(
    text: &str,
    months: &[&str; 12],
    two_digit_day: bool,
) -> Option<(i32, u32, u32)> {
    let (month_str, rest) = text.split_once(' ')?;
    let month = month_index(month_str, months)?;
    let (day_str, year_str) = rest.split_once(", ")?;
    let day = parse_day(day_str, two_digit_day)?;
    let year = parse_year(year_str)?;
    Some((year, month, day))
}

fn parse_day_month_year(text: &str, months: &[&str; 12]) -> Option<(i32, u32, u32)> {
    let (day_str, rest) = text.split_once(' ')?;
    let (month_str, year_str) = rest.split_once(' ')?;
    let day = parse_day(day_str, false)?;
    let month = month_index(month_str, months)?;
    let year = parse_year(year_str)?;
    Some((year, month, day))
}

fn month_index(name: &str, months: &[&str; 12]) -> Option<u32> {
    months
        .iter()
        .position(|candidate| *candidate == name)
        .and_then(|index| u32::try_from(index + 1).ok())
}

fn parse_day(text: &str, two_digit_only: bool) -> Option<u32> {
    let valid_len = if two_digit_only {
        text.len() == 2
    } else {
        matches!(text.len(), 1 | 2)
    };
    if !valid_len || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn parse_year(text: &str) -> Option<i32> {
    if text.len() != 4 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

pub(crate) fn relative(label: &str, now: i64) -> Option<i64> {
    let text = &label[label.find(|c: char| c.is_ascii_digit())?..];
    let split = text.find(|c: char| !c.is_ascii_digit())?;
    let amount = text[..split].parse::<u32>().ok()?;
    let unit = text[split..].split_whitespace().next()?;
    if matches!(unit, "mo" | "y") {
        let months = if unit == "y" {
            amount.checked_mul(12)?
        } else {
            amount
        };
        return Some(
            Local
                .timestamp_millis_opt(now)
                .single()?
                .checked_sub_months(chrono::Months::new(months))?
                .timestamp_millis(),
        );
    }
    let seconds = match unit {
        "w" => 604_800,
        "d" => 86_400,
        "h" => 3600,
        "m" | "min" => 60,
        "s" => 1,
        _ => return None,
    };
    now.checked_sub(i64::from(amount) * seconds * 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_units_distinguish_minutes_and_months() {
        let now = Local
            .with_ymd_and_hms(2024, 3, 31, 13, 0, 0)
            .single()
            .unwrap();
        let feb = Local
            .with_ymd_and_hms(2024, 2, 29, 13, 0, 0)
            .single()
            .unwrap();
        assert_eq!(
            relative("1mo ago", now.timestamp_millis()),
            Some(feb.timestamp_millis())
        );
        assert_eq!(relative("10 min ago", 900_000), Some(300_000));
        assert_eq!(relative("unknown", 0), None);
    }

    #[test]
    fn matches_indonesian_short_months_strictly() {
        assert_eq!(
            parse_ymd("Mei 28, 2022", "MMM d, yyyy", "id"),
            Some((2022, 5, 28))
        );
        assert_eq!(
            parse_ymd("Agu 7, 2021", "MMM d, yyyy", "id"),
            Some((2021, 8, 7))
        );
        assert_eq!(parse_ymd("Desember 30, 2022", "MMM d, yyyy", "id"), None);
    }

    #[test]
    fn matches_indonesian_full_months_with_two_digit_day() {
        assert_eq!(
            parse_ymd("Desember 05, 2022", "MMMM dd, yyyy", "id"),
            Some((2022, 12, 5))
        );
        assert_eq!(parse_ymd("Desember 5, 2022", "MMMM dd, yyyy", "id"), None);
    }

    #[test]
    fn replaces_thai_months_for_oremanga() {
        let replaced = replace_thai_months("15 มกราคม 2024");
        assert_eq!(replaced, "15 January 2024");
        assert_eq!(
            parse_ymd(&replaced, "d MMMM yyyy", "en"),
            Some((2024, 1, 15))
        );
    }

    #[test]
    fn resolves_local_midnight() -> Result<(), Box<dyn std::error::Error>> {
        let local = Local
            .with_ymd_and_hms(2022, 5, 28, 0, 0, 0)
            .earliest()
            .ok_or("local midnight exists")?;
        assert_eq!(
            parse_date("Mei 28, 2022", "MMM d, yyyy", "id", false),
            local.timestamp_millis()
        );
        Ok(())
    }
}
