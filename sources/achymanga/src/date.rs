use std::sync::LazyLock;

use chrono::{DateTime, Months, TimeDelta, Utc};
use regex::Regex;

static RELATIVE_DATE_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    // INFALLIBLE: constant valid regex
    #[expect(clippy::unwrap_used, reason = "constant valid regex")]
    Regex::new(r"([0-9]+)\s*(\p{L}+)").unwrap()
});

#[derive(Debug, PartialEq, Eq)]
enum Unit {
    Seconds,
    Minutes,
    Hours,
    Days,
    Weeks,
    Months,
    Years,
}

fn unit_for(label: &str) -> Option<Unit> {
    let lower = label.to_lowercase();
    match lower.chars().next()? {
        's' if lower.starts_with("sem") => Some(Unit::Weeks),
        's' => Some(Unit::Seconds),
        'm' if lower.starts_with("mes") || lower.starts_with("mo") => Some(Unit::Months),
        'm' => Some(Unit::Minutes),
        'h' => Some(Unit::Hours),
        'd' => Some(Unit::Days),
        'w' => Some(Unit::Weeks),
        'a' | 'y' => Some(Unit::Years),
        _ => None,
    }
}

fn shift(now: DateTime<Utc>, amount: i64, unit: &Unit) -> Option<DateTime<Utc>> {
    match unit {
        Unit::Seconds => now.checked_sub_signed(TimeDelta::try_seconds(amount)?),
        Unit::Minutes => now.checked_sub_signed(TimeDelta::try_minutes(amount)?),
        Unit::Hours => now.checked_sub_signed(TimeDelta::try_hours(amount)?),
        Unit::Days => now.checked_sub_signed(TimeDelta::try_days(amount)?),
        Unit::Weeks => now.checked_sub_signed(TimeDelta::try_weeks(amount)?),
        Unit::Months => now.checked_sub_months(Months::new(u32::try_from(amount).ok()?)),
        Unit::Years => {
            let months = u32::try_from(amount.checked_mul(12)?).ok()?;
            now.checked_sub_months(Months::new(months))
        }
    }
}

pub fn relative_date(text: Option<&str>, now_ms: i64) -> i64 {
    let Some(captures) = text.and_then(|raw| RELATIVE_DATE_REGEX.captures(raw)) else {
        return 0;
    };
    let Ok(amount) = captures[1].parse::<i64>() else {
        return 0;
    };
    let Some(unit) = unit_for(&captures[2]) else {
        return 0;
    };
    let Some(now) = DateTime::<Utc>::from_timestamp_millis(now_ms) else {
        return 0;
    };
    shift(now, amount, &unit).map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW_MS: i64 = 1_797_306_706_527;

    #[test]
    fn missing_text_is_zero() {
        assert_eq!(relative_date(None, NOW_MS), 0);
        assert_eq!(relative_date(Some("sin fecha"), NOW_MS), 0);
    }

    #[test]
    fn units_follow_the_spanish_and_english_labels() {
        assert_eq!(unit_for("segundos"), Some(Unit::Seconds));
        assert_eq!(unit_for("semanas"), Some(Unit::Weeks));
        assert_eq!(unit_for("minutos"), Some(Unit::Minutes));
        assert_eq!(unit_for("meses"), Some(Unit::Months));
        assert_eq!(unit_for("mo"), Some(Unit::Months));
        assert_eq!(unit_for("horas"), Some(Unit::Hours));
        assert_eq!(unit_for("días"), Some(Unit::Days));
        assert_eq!(unit_for("años"), Some(Unit::Years));
        assert_eq!(unit_for("yr"), Some(Unit::Years));
        assert_eq!(unit_for("x"), None);
    }

    #[test]
    fn two_months_subtract_calendar_months() {
        let expected = DateTime::<Utc>::from_timestamp_millis(NOW_MS)
            .and_then(|now| now.checked_sub_months(Months::new(2)))
            .map(|date| date.timestamp_millis());
        assert_eq!(expected, Some(relative_date(Some("hace 2 meses"), NOW_MS)));
    }

    #[test]
    fn days_are_a_fixed_offset_from_now() {
        assert_eq!(
            relative_date(Some("3 días"), NOW_MS),
            NOW_MS - 3 * 86_400_000
        );
    }
}
