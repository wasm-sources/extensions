use std::sync::LazyLock;

use chrono::{DateTime, Datelike, Duration, Months, NaiveDate, Utc};
use regex::Regex;

static RELATIVE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"il y a ([0-9]+) ([A-Za-z0-9_]+)").ok());
static ABSOLUTE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"le (.*)").ok());

pub(crate) fn parse(date: &str, now: i64) -> i64 {
    let lower = date.to_lowercase();
    if lower.starts_with("il y a") {
        return relative(&lower, now).unwrap_or_default();
    }
    for (prefix, offset) in [("avant-hier", 2), ("hier", 1), ("aujourd'hui", 0)] {
        if lower.starts_with(prefix) {
            return DateTime::from_timestamp_millis(now)
                .and_then(|now| now.date_naive().checked_sub_signed(Duration::days(offset)))
                .and_then(midnight)
                .unwrap_or_default();
        }
    }
    let date = ABSOLUTE
        .as_ref()
        .and_then(|regex| regex.captures(date))
        .and_then(|captures| captures.get(1))
        .map_or(date, |matched| matched.as_str());
    absolute(date).and_then(midnight).unwrap_or_default()
}

fn midnight(date: NaiveDate) -> Option<i64> {
    Some(date.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis())
}

fn relative(date: &str, now: i64) -> Option<i64> {
    let captures = RELATIVE.as_ref()?.captures(date)?;
    let amount: i32 = captures[1].parse().ok()?;
    let amount = i64::from(amount);
    let now: DateTime<Utc> = DateTime::from_timestamp_millis(now)?;
    let adjusted = match &captures[2] {
        "minute" | "minutes" => now.checked_sub_signed(Duration::minutes(amount)),
        "heure" | "heures" => now.checked_sub_signed(Duration::hours(amount)),
        "jour" | "jours" => now.checked_sub_signed(Duration::days(amount)),
        "semaine" | "semaines" => now.checked_sub_signed(Duration::days(amount * 7)),
        "mois" => now.checked_sub_months(Months::new(u32::try_from(amount).ok()?)),
        "an" | "ans" => now.checked_sub_months(Months::new(u32::try_from(amount * 12).ok()?)),
        _ => Some(now),
    }?;
    let millis = adjusted.timestamp_millis();
    Some(millis - millis.rem_euclid(60_000))
}

fn absolute(date: &str) -> Option<NaiveDate> {
    let (day, rest) = date.split_once(' ')?;
    let (month, year) = rest.split_once(' ')?;
    let day: u32 = day.parse().ok()?;
    let year = year.parse().ok()?;
    let months = [
        "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.",
        "déc.",
    ];
    let month = u32::try_from(
        months
            .iter()
            .position(|name| *name == month.to_lowercase())?,
    )
    .ok()?
        + 1;
    let first = NaiveDate::from_ymd_opt(year, month, 1)?;
    if !(1..=31).contains(&day) {
        return None;
    }
    let candidate = first.checked_add_signed(Duration::days(i64::from(day - 1)))?;
    if candidate.month() == month {
        Some(candidate)
    } else {
        candidate.with_day(1)?.pred_opt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn millis(date: &str) -> i64 {
        DateTime::parse_from_rfc3339(date)
            .unwrap()
            .timestamp_millis()
    }

    #[test]
    fn parses_french_absolute_and_calendar_dates() {
        let now = millis("2024-03-31T13:48:22.123Z");
        assert_eq!(
            parse("Publié le 4 FÉVR. 2023", now),
            millis("2023-02-04T00:00:00Z")
        );
        assert_eq!(
            parse("avant-hier à midi", now),
            millis("2024-03-29T00:00:00Z")
        );
        assert_eq!(parse("Il y a 1 mois", now), millis("2024-02-29T13:48:00Z"));
        assert_eq!(
            parse("Il y a 2 heures", now),
            millis("2024-03-31T11:48:00Z")
        );
        assert_eq!(
            parse("Il y a 2 années", now),
            millis("2024-03-31T13:48:00Z")
        );
        assert_eq!(parse("date inconnue", now), 0);
    }
}
