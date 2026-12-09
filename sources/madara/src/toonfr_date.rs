use std::sync::LazyLock;

use chrono::{DateTime, Datelike, Days, Months, NaiveDate, TimeDelta, TimeZone};
use chrono_tz::{Europe::Paris, Tz};
use regex::Regex;

static RELATIVE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?:il y a\s+)?(\d+)\s*([a-zà-ÿ.]+)(?:\s+ago)?").ok());
static NAMED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"^(?:([a-zà-ÿ.]+)\s+(\d{1,2})|((?:\d{1,2}))\s+([a-zà-ÿ.]+))(?:,?\s+(\d{4}))?$").ok()
});
static NUMERIC: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(\d{1,2})[/.-](\d{1,2})[/.-](\d{2,4})$").ok());

const MONTHS: [&[&str]; 12] = [
    &["janv", "jan", "janvier"],
    &[
        "fev", "fevr", "fév", "févr", "fevrier", "février", "feb", "february",
    ],
    &["mar", "mars"],
    &["avr", "avril", "apr", "april"],
    &["mai", "may"],
    &["juin", "jun", "june"],
    &["juil", "juillet", "jul", "july"],
    &["aout", "août", "aug", "august"],
    &["sep", "sept", "septembre", "september"],
    &["oct", "octobre", "october"],
    &["nov", "novembre", "november"],
    &["dec", "déc", "decembre", "décembre", "december"],
];

fn midnight(date: NaiveDate) -> Option<i64> {
    Some(
        Paris
            .from_local_datetime(&date.and_hms_opt(0, 0, 0)?)
            .single()?
            .timestamp_millis(),
    )
}

fn relative(value: &str, now: DateTime<Tz>) -> Option<i64> {
    if value.starts_with("today") || value.starts_with("aujourd'hui") {
        return midnight(now.date_naive());
    }
    if value.starts_with("yesterday") || value.starts_with("hier") {
        return midnight(now.date_naive().pred_opt()?);
    }
    let captures = RELATIVE.as_ref()?.captures(value)?;
    let amount = captures.get(1)?.as_str().parse::<i64>().ok()?;
    let unit = captures.get(2)?.as_str();
    let starts = |words: &[&str]| words.iter().any(|word| unit.starts_with(word));
    let result = if starts(&["an", "year"]) {
        now.checked_sub_months(Months::new(u32::try_from(amount.checked_mul(12)?).ok()?))
    } else if starts(&["mois", "month"]) {
        now.checked_sub_months(Months::new(u32::try_from(amount).ok()?))
    } else if starts(&["jour", "day", "semaine", "week"]) {
        let days = if starts(&["semaine", "week"]) {
            amount.checked_mul(7)?
        } else {
            amount
        };
        now.checked_sub_days(Days::new(u64::try_from(days).ok()?))
    } else {
        let seconds = if starts(&["sec"]) {
            1
        } else if starts(&["min"]) {
            60
        } else if starts(&["heure", "hour"]) {
            3600
        } else {
            return None;
        };
        now.checked_sub_signed(TimeDelta::try_seconds(amount.checked_mul(seconds)?)?)
    }?;
    Some(result.timestamp_millis())
}

fn named(value: &str, today: NaiveDate) -> Option<i64> {
    let captures = NAMED.as_ref()?.captures(value)?;
    let month = captures
        .get(1)
        .or_else(|| captures.get(4))?
        .as_str()
        .trim_end_matches('.');
    let day = captures
        .get(2)
        .or_else(|| captures.get(3))?
        .as_str()
        .parse()
        .ok()?;
    let month = u32::try_from(MONTHS.iter().position(|names| names.contains(&month))? + 1).ok()?;
    let year = captures.get(5).and_then(|year| year.as_str().parse().ok());
    let mut date = NaiveDate::from_ymd_opt(year.unwrap_or_else(|| today.year()), month, day)?;
    if year.is_none() && date > today {
        date = date.checked_sub_months(Months::new(12))?;
    }
    midnight(date)
}

fn numeric(value: &str) -> Option<i64> {
    let captures = NUMERIC.as_ref()?.captures(value)?;
    let day = captures.get(1)?.as_str().parse().ok()?;
    let month = captures.get(2)?.as_str().parse().ok()?;
    let year = captures.get(3)?.as_str().parse::<i32>().ok()?;
    let year = if year < 100 { year + 2000 } else { year };
    midnight(NaiveDate::from_ymd_opt(year, month, day)?)
}

pub(crate) fn parse(input: &str, pattern: &str, locale: &str, clock: i64) -> i64 {
    let Some(now) = Paris.timestamp_millis_opt(clock).single() else {
        return 0;
    };
    let input = input.trim();
    let normalized = input.to_lowercase();
    if let Some(date) = relative(&normalized, now) {
        return date;
    }
    let fallback = super::date::parse(input, pattern, locale, clock);
    if fallback != 0 {
        return fallback;
    }
    named(&normalized, now.date_naive())
        .or_else(|| numeric(&normalized))
        .unwrap_or_default()
}
