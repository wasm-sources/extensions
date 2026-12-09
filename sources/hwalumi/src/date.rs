use chrono::{Local, Months, TimeZone};

pub fn parse_relative_date(date_str: Option<&str>, now_ms: i64) -> i64 {
    let Some(raw) = date_str else {
        return 0;
    };
    let trimmed = raw.trim().to_lowercase();
    if trimmed.is_empty() {
        return 0;
    }
    if trimmed == "baru saja" {
        return now_ms;
    }

    let Some(number) = first_number(&trimmed) else {
        return 0;
    };

    if trimmed.contains("detik") {
        now_ms.saturating_sub(number.saturating_mul(1_000))
    } else if trimmed.contains("menit") {
        now_ms.saturating_sub(number.saturating_mul(60_000))
    } else if trimmed.contains("jam") {
        now_ms.saturating_sub(number.saturating_mul(3_600_000))
    } else if trimmed.contains("hari") {
        now_ms.saturating_sub(number.saturating_mul(86_400_000))
    } else if trimmed.contains("minggu") {
        now_ms.saturating_sub(number.saturating_mul(7 * 86_400_000))
    } else if trimmed.contains("bulan") {
        subtract_months(now_ms, number)
    } else if trimmed.contains("tahun") {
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
        .map_or(0, |dt| dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_indonesian_relative_dates() {
        let now = 1_796_549_171_569;
        assert_eq!(parse_relative_date(Some("baru saja"), now), now);
        assert_eq!(parse_relative_date(Some("Baru Saja"), now), now);
        assert_eq!(
            parse_relative_date(Some("10 detik lalu"), now),
            now - 10_000
        );
        assert_eq!(
            parse_relative_date(Some("5 menit lalu"), now),
            now - 300_000
        );
        assert_eq!(
            parse_relative_date(Some("2 jam lalu"), now),
            now - 7_200_000
        );
        assert_eq!(
            parse_relative_date(Some("3 hari lalu"), now),
            now - 3 * 86_400_000
        );
        assert_eq!(
            parse_relative_date(Some("2 minggu lalu"), now),
            now - 14 * 86_400_000
        );
        assert!(parse_relative_date(Some("1 bulan lalu"), now) < now);
        assert!(parse_relative_date(Some("1 tahun lalu"), now) < now);
    }

    #[test]
    fn returns_zero_on_blank_or_unknown() {
        let now = 1_796_549_171_569;
        assert_eq!(parse_relative_date(None, now), 0);
        assert_eq!(parse_relative_date(Some(""), now), 0);
        assert_eq!(parse_relative_date(Some("   "), now), 0);
        assert_eq!(parse_relative_date(Some("kemarin"), now), 0);
        assert_eq!(parse_relative_date(Some("2 days ago"), now), 0);
    }
}
