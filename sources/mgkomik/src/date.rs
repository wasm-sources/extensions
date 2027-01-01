use chrono::{Local, Months, TimeZone};

pub(crate) fn parse_relative_date(text: &str, now_ms: i64) -> i64 {
    let Some(number) = first_number(text) else {
        return 0;
    };
    let lower = text.to_lowercase();
    let millis = |unit: i64| now_ms.saturating_sub(number.saturating_mul(unit));
    if lower.contains("second") || lower.contains("detik") {
        millis(1_000)
    } else if lower.contains("minute") || lower.contains("menit") {
        millis(60_000)
    } else if lower.contains("hour") || lower.contains("jam") {
        millis(3_600_000)
    } else if lower.contains("day") || lower.contains("hari") {
        millis(86_400_000)
    } else if lower.contains("week") || lower.contains("minggu") {
        millis(604_800_000)
    } else if lower.contains("month") || lower.contains("bulan") {
        subtract_months(now_ms, number)
    } else if lower.contains("year") || lower.contains("tahun") {
        subtract_months(now_ms, number.saturating_mul(12))
    } else {
        0
    }
}

fn first_number(text: &str) -> Option<i64> {
    let start = text.find(|ch: char| ch.is_ascii_digit())?;
    let rest = &text[start..];
    let end = rest
        .find(|ch: char| !ch.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

fn subtract_months(now_ms: i64, months: i64) -> i64 {
    let Ok(months) = u32::try_from(months) else {
        return 0;
    };
    let Some(now) = Local.timestamp_millis_opt(now_ms).earliest() else {
        return 0;
    };
    now.checked_sub_months(Months::new(months))
        .map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_586_129_478;

    #[test]
    fn subtracts_whole_units() {
        assert_eq!(parse_relative_date("30 seconds ago", NOW), NOW - 30_000);
        assert_eq!(parse_relative_date("5 minutes ago", NOW), NOW - 300_000);
        assert_eq!(parse_relative_date("2 jam lalu", NOW), NOW - 7_200_000);
        assert_eq!(parse_relative_date("3 days ago", NOW), NOW - 259_200_000);
        assert_eq!(parse_relative_date("1 week ago", NOW), NOW - 604_800_000);
        assert_eq!(
            parse_relative_date("2 minggu lalu", NOW),
            NOW - 1_209_600_000
        );
    }

    #[test]
    fn subtracts_calendar_months() {
        let now = 1_767_225_600_000;
        let one_month = parse_relative_date("1 month ago", now);
        assert!(one_month < now);
        assert_eq!(parse_relative_date("0 months ago", now), now);
        assert_eq!(
            parse_relative_date("1 year ago", now),
            parse_relative_date("12 months ago", now)
        );
    }

    #[test]
    fn unknown_text_is_zero() {
        assert_eq!(parse_relative_date("", NOW), 0);
        assert_eq!(parse_relative_date("kemarin", NOW), 0);
        assert_eq!(parse_relative_date("soon", NOW), 0);
    }
}
