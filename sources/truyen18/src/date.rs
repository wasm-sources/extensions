const VIETNAM_OFFSET_SECONDS: i64 = 7 * 3600;

pub(crate) fn parse_chapter_date(text: &str, now_ms: i64) -> i64 {
    if text.trim().is_empty() {
        return 0;
    }
    let relative = parse_relative(text.to_lowercase().as_str(), now_ms);
    if relative != 0 {
        return relative;
    }
    parse_day_month_year(text.trim()).map_or(0, |(year, month, day)| {
        let days = days_from_civil(year, month, day);
        (days * 86_400 - VIETNAM_OFFSET_SECONDS) * 1000
    })
}

fn parse_relative(text: &str, now_ms: i64) -> i64 {
    if text.contains("vừa xong") {
        return now_ms;
    }
    let Some(amount) = first_number(text) else {
        return 0;
    };
    let seconds_per_unit = if text.contains("giây") {
        1
    } else if text.contains("phút") {
        60
    } else if text.contains("giờ") {
        3_600
    } else if text.contains("ngày") {
        86_400
    } else if text.contains("tuần") {
        7 * 86_400
    } else if text.contains("tháng") {
        30 * 86_400
    } else if text.contains("năm") {
        365 * 86_400
    } else {
        return 0;
    };
    now_ms.saturating_sub(amount.saturating_mul(seconds_per_unit).saturating_mul(1000))
}

fn first_number(text: &str) -> Option<i64> {
    let start = text.find(|ch: char| ch.is_ascii_digit())?;
    let digits: String = text[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

fn parse_day_month_year(text: &str) -> Option<(i64, u32, u32)> {
    let mut parts = text.split('/');
    let day = parts.next()?.trim().parse::<u32>().ok()?;
    let month = parts.next()?.trim().parse::<u32>().ok()?;
    let year = parts.next()?.trim().parse::<i64>().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some((year, month, day))
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day = i64::from(day);
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_584_711_981;

    #[test]
    fn subtracts_relative_units_from_now() {
        assert_eq!(
            parse_chapter_date("175 ngày trước", NOW),
            NOW - 175 * 86_400_000
        );
        assert_eq!(parse_chapter_date("2 giờ trước", NOW), NOW - 2 * 3_600_000);
        assert_eq!(parse_chapter_date("vừa xong", NOW), NOW);
        assert_eq!(
            parse_chapter_date("3 tuần trước", NOW),
            NOW - 21 * 86_400_000
        );
    }

    #[test]
    fn parses_absolute_dates_at_the_start_of_the_day_in_vietnam() {
        assert_eq!(parse_chapter_date("01/12/2025", NOW), 1_764_522_000_000);
        assert_eq!(parse_chapter_date("", NOW), 0);
        assert_eq!(parse_chapter_date("someday", NOW), 0);
    }
}
