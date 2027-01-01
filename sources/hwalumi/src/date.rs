pub(crate) fn parse_relative_date(date_str: Option<&str>, now_ms: i64) -> i64 {
    let Some(raw) = date_str.filter(|raw| !raw.trim().is_empty()) else {
        return 0;
    };
    let text = raw.to_lowercase();
    let Some(number) = first_number(&text) else {
        return 0;
    };
    let unit_ms: i64 = if text.contains("detik") {
        1_000
    } else if text.contains("menit") {
        60_000
    } else if text.contains("jam") {
        3_600_000
    } else if text.contains("hari") {
        86_400_000
    } else if text.contains("minggu") {
        7 * 86_400_000
    } else if text.contains("bulan") {
        30 * 86_400_000
    } else if text.contains("tahun") {
        365 * 86_400_000
    } else {
        return 0;
    };
    now_ms.saturating_sub(number.saturating_mul(unit_ms))
}

fn first_number(text: &str) -> Option<i64> {
    let start = text.find(|ch: char| ch.is_ascii_digit())?;
    let rest = &text[start..];
    let end = rest
        .find(|ch: char| !ch.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_indonesian_relative_dates() {
        let now = 1_796_549_171_569;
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
        assert_eq!(
            parse_relative_date(Some("1 bulan lalu"), now),
            now - 30 * 86_400_000
        );
        assert_eq!(
            parse_relative_date(Some("1 tahun lalu"), now),
            now - 365 * 86_400_000
        );
    }

    #[test]
    fn returns_zero_on_blank_or_unknown() {
        let now = 1_796_549_171_569;
        assert_eq!(parse_relative_date(None, now), 0);
        assert_eq!(parse_relative_date(Some(""), now), 0);
        assert_eq!(parse_relative_date(Some("   "), now), 0);
        assert_eq!(parse_relative_date(Some("baru saja"), now), 0);
        assert_eq!(parse_relative_date(Some("kemarin"), now), 0);
        assert_eq!(parse_relative_date(Some("2 days ago"), now), 0);
    }
}
