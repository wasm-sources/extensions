use chrono::{DateTime, Datelike, Days, Local, Months, NaiveDate, TimeDelta, TimeZone};

const MONTHS: [&str; 12] = [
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

pub(crate) fn chapter_date(text: &str, now_ms: i64) -> i64 {
    let date = text.split_once(", ").map_or(text, |(_, date)| date);
    let Some(now) = Local.timestamp_millis_opt(now_ms).single() else {
        return 0;
    };
    let lower = date.to_lowercase();
    if lower.ends_with(" ago")
        && let Some(relative) = relative_date(&lower, &now)
    {
        return relative.timestamp_millis();
    }
    let today = now.date_naive();
    let day = if lower.starts_with("yesterday") {
        today.pred_opt()
    } else if lower.starts_with("today") {
        Some(today)
    } else if lower.starts_with("tomorrow") {
        today.succ_opt()
    } else {
        absolute_date(date, today.year())
    };
    day.and_then(|day| day.and_hms_opt(0, 0, 0))
        .and_then(|midnight| Local.from_local_datetime(&midnight).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

fn absolute_date(date: &str, current_year: i32) -> Option<NaiveDate> {
    let (year, month, day) = if date.contains('.') {
        let mut parts = date.split('.');
        let year = parts.next()?;
        let month = parts.next()?;
        let day = parts.next()?;
        if year.len() != 4 || month.len() != 2 || day.len() != 2 || parts.next().is_some() {
            return None;
        }
        (year.parse().ok()?, month.parse().ok()?, day.parse().ok()?)
    } else {
        let (ordinal, rest) = date.split_once(' ')?;
        let (day, suffix) = ordinal.split_at_checked(2)?;
        if !matches!(suffix, "st" | "nd" | "rd" | "th") {
            return None;
        }
        let (month, year) = if let Some((month, year)) = rest.split_once(", ") {
            (month, year.parse().ok()?)
        } else {
            (rest, current_year)
        };
        let month = MONTHS.iter().position(|&name| name == month)? + 1;
        (year, u32::try_from(month).ok()?, day.parse().ok()?)
    };
    if !(1..=31).contains(&day) || year <= 0 {
        return None;
    }
    (1..=day)
        .rev()
        .find_map(|day| NaiveDate::from_ymd_opt(year, month, day))
}

fn relative_date(date: &str, now: &DateTime<Local>) -> Option<DateTime<Local>> {
    let mut parts = date.split(' ');
    let count: i64 = parts.next()?.parse().ok()?;
    let unit = parts.next()?;
    if parts.next()? != "ago" {
        return None;
    }
    let unit = unit.strip_suffix('s').unwrap_or(unit);
    let magnitude = count.unsigned_abs();
    match unit {
        "year" | "yr" | "month" => {
            let months = if unit == "month" {
                magnitude
            } else {
                magnitude.checked_mul(12)?
            };
            let months = Months::new(u32::try_from(months).ok()?);
            if count < 0 {
                now.checked_add_months(months)
            } else {
                now.checked_sub_months(months)
            }
        }
        "week" | "wk" | "day" => {
            let days = if unit == "day" {
                magnitude
            } else {
                magnitude.checked_mul(7)?
            };
            let days = Days::new(days);
            if count < 0 {
                now.checked_add_days(days)
            } else {
                now.checked_sub_days(days)
            }
        }
        "hour" | "hr" => now.checked_sub_signed(TimeDelta::try_hours(count)?),
        "minute" | "min" => now.checked_sub_signed(TimeDelta::try_minutes(count)?),
        "second" | "sec" => now.checked_sub_signed(TimeDelta::try_seconds(count)?),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_formats_use_smart_day_resolution() {
        assert_eq!(
            absolute_date("2023.02.31", 2026),
            NaiveDate::from_ymd_opt(2023, 2, 28)
        );
        assert_eq!(
            absolute_date("01th March, 2022", 2026),
            NaiveDate::from_ymd_opt(2022, 3, 1)
        );
        assert_eq!(
            absolute_date("02nd March", 2026),
            NaiveDate::from_ymd_opt(2026, 3, 2)
        );
        assert_eq!(absolute_date("2 March", 2026), None);
    }

    #[test]
    fn date_after_credit_uses_the_injected_clock() {
        assert_eq!(chapter_date("by Group, 2 hrs ago", 8_000_123), 800_123);
        assert_eq!(chapter_date("by Group, ieri", 8_000_123), 0);
        assert_eq!(
            chapter_date("by Group, 10th March, 2020", 8_000_123),
            chapter_date("2020.03.10", 8_000_123)
        );
    }
}
