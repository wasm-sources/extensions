const PAGE_CACHE_MAX_AGE_MS: i64 = 5 * 60 * 1000;
const MONTH_DAYS: i64 = 30;

const NUMBER: &str = "0123456789";

const UNITS: &[(&[&str], i64)] = &[
    (&["ثانية", "ثوان"], 1000),
    (&["دقيقتين", "دقيقة", "دقائق"], 60 * 1000),
    (&["ساعتين", "ساعة", "ساعات"], 60 * 60 * 1000),
    (&["يومين", "يوم", "أيام"], 24 * 60 * 60 * 1000),
    (&["أسبوعين", "أسبوع", "أسابيع"], 7 * 24 * 60 * 60 * 1000),
    (
        &["شهرين", "شهر", "أشهر", "شهور"],
        MONTH_DAYS * 24 * 60 * 60 * 1000,
    ),
    (&["سنتين", "سنة", "سنوات"], 365 * 24 * 60 * 60 * 1000),
];

const DUALS: &[&str] = &["دقيقتين", "ساعتين", "يومين", "أسبوعين", "شهرين", "سنتين"];

fn number_in(text: &str) -> Option<i64> {
    let digits: String = text
        .chars()
        .skip_while(|ch| !NUMBER.contains(*ch))
        .take_while(|ch| NUMBER.contains(*ch))
        .collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

pub(crate) fn parse_relative_date(text: &str, known_date: Option<i64>, now_ms: i64) -> i64 {
    let count = number_in(text);
    let Some((unit_ms, dual)) = UNITS.iter().find_map(|(words, unit)| {
        words
            .iter()
            .find(|word| text.contains(**word))
            .map(|word| (*unit, DUALS.contains(word)))
    }) else {
        return 0;
    };
    let amount = count.unwrap_or(if dual { 2 } else { 1 });
    let newest = now_ms - unit_ms.saturating_mul(amount);
    let oldest = now_ms - unit_ms.saturating_mul(amount.saturating_add(1)) - PAGE_CACHE_MAX_AGE_MS;
    known_date
        .filter(|known| (*known >= oldest) && (*known <= newest))
        .unwrap_or(newest)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_550_461_528;

    #[test]
    fn reads_the_count_and_the_unit() {
        assert_eq!(
            parse_relative_date("منذ 6 أيام", None, NOW),
            NOW - 6 * 86_400_000
        );
        assert_eq!(
            parse_relative_date("منذ 8 أشهر", None, NOW),
            NOW - 8 * 30 * 86_400_000
        );
        assert_eq!(
            parse_relative_date("منذ 2 ساعات", None, NOW),
            NOW - 2 * 3_600_000
        );
        assert_eq!(
            parse_relative_date("منذ 30 دقيقة", None, NOW),
            NOW - 30 * 60_000
        );
    }

    #[test]
    fn duals_count_as_two() {
        assert_eq!(
            parse_relative_date("منذ يومين", None, NOW),
            NOW - 2 * 86_400_000
        );
        assert_eq!(
            parse_relative_date("منذ شهرين", None, NOW),
            NOW - 2 * 30 * 86_400_000
        );
    }

    #[test]
    fn a_single_unit_counts_as_one() {
        assert_eq!(parse_relative_date("منذ يوم", None, NOW), NOW - 86_400_000);
    }

    #[test]
    fn a_known_date_inside_the_window_is_kept() {
        let known = NOW - 8 * 30 * 86_400_000 - 60 * 60 * 1000;
        assert_eq!(parse_relative_date("منذ 8 أشهر", Some(known), NOW), known);
        let stale = NOW - 20 * 30 * 86_400_000;
        assert_eq!(
            parse_relative_date("منذ 8 أشهر", Some(stale), NOW),
            NOW - 8 * 30 * 86_400_000
        );
    }

    #[test]
    fn unknown_text_is_zero() {
        assert_eq!(parse_relative_date("", None, NOW), 0);
        assert_eq!(parse_relative_date("غير معروف", None, NOW), 0);
    }
}
