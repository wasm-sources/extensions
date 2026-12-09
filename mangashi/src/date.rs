use chrono::{DateTime, FixedOffset, Months, NaiveDate, TimeDelta, TimeZone, Utc};

const SITE_OFFSET_SECS: i32 = 7 * 3600;

#[must_use]
pub fn parse_chapter_date(raw: &str, now_ms: i64) -> i64 {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return 0;
    }
    if is_absolute(trimmed) {
        return parse_absolute(trimmed);
    }
    parse_relative(trimmed, now_ms)
}

pub(crate) fn is_absolute(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 10
        && bytes[2] == b'.'
        && bytes[5] == b'.'
        && bytes[0..2].iter().all(u8::is_ascii_digit)
        && bytes[3..5].iter().all(u8::is_ascii_digit)
        && bytes[6..10].iter().all(u8::is_ascii_digit)
}

fn parse_absolute(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text, "%d.%m.%Y") else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    FixedOffset::east_opt(SITE_OFFSET_SECS)
        .and_then(|zone| zone.from_local_datetime(&naive).single())
        .map_or(0, |date| date.timestamp_millis())
}

fn parse_relative(text: &str, now_ms: i64) -> i64 {
    let lower = text.to_lowercase();
    if !is_relative(&lower) {
        return 0;
    }
    let Some(amount) = first_number(&lower) else {
        return 0;
    };
    let Some(now) = timestamp(now_ms) else {
        return 0;
    };
    let shifted = if lower.contains("сек") {
        now.checked_sub_signed(TimeDelta::seconds(i64::from(amount)))
    } else if lower.contains("мин") {
        now.checked_sub_signed(TimeDelta::minutes(i64::from(amount)))
    } else if lower.contains("час") {
        now.checked_sub_signed(TimeDelta::hours(i64::from(amount)))
    } else if lower.contains("дн") || lower.contains("день") || lower.contains("дня") {
        now.checked_sub_signed(TimeDelta::days(i64::from(amount)))
    } else if lower.contains("недел") {
        now.checked_sub_signed(TimeDelta::weeks(i64::from(amount)))
    } else if lower.contains("месяц") {
        shift_months(now, amount)
    } else if lower.contains("год") || lower.contains("лет") {
        amount
            .checked_mul(12)
            .and_then(|months| shift_months(now, months))
    } else {
        None
    };
    shifted.map_or(0, |date| date.timestamp_millis())
}

pub(crate) fn is_relative(lower: &str) -> bool {
    const UNITS: [&str; 10] = [
        "сек",
        "мин",
        "час",
        "дн",
        "день",
        "дня",
        "недел",
        "месяц",
        "год",
        "лет",
    ];
    UNITS.into_iter().any(|unit| {
        lower.match_indices(unit).any(|(index, _)| {
            lower[..index]
                .trim_end()
                .ends_with(|c: char| c.is_ascii_digit())
        })
    })
}

fn first_number(text: &str) -> Option<u32> {
    let digits: String = text
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

fn timestamp(now_ms: i64) -> Option<DateTime<FixedOffset>> {
    let utc = Utc.timestamp_millis_opt(now_ms).single()?;
    let zone = FixedOffset::east_opt(SITE_OFFSET_SECS)?;
    Some(utc.with_timezone(&zone))
}

fn shift_months(date: DateTime<FixedOffset>, months: u32) -> Option<DateTime<FixedOffset>> {
    date.checked_sub_months(Months::new(months))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_586_925_343;

    #[test]
    fn absolute_dates_start_the_day_in_the_site_zone() {
        assert_eq!(parse_chapter_date("01.02.2021", 0), 1_612_112_400_000);
        assert_eq!(parse_chapter_date(" 15.07.2019 ", 0), 1_563_123_600_000);
        assert_eq!(parse_chapter_date("31.02.2021", 0), 0);
    }

    #[test]
    fn relative_dates_are_counted_back_from_the_injected_clock() {
        assert_eq!(parse_chapter_date("15 секунд назад", NOW), NOW - 15_000);
        assert_eq!(parse_chapter_date("3 минуты", NOW), NOW - 180_000);
        assert_eq!(parse_chapter_date("2 часа", NOW), NOW - 7_200_000);
        assert_eq!(parse_chapter_date("6 дней", NOW), NOW - 518_400_000);
        assert_eq!(parse_chapter_date("1 неделю", NOW), NOW - 604_800_000);
        assert_eq!(parse_chapter_date("1 месяц", NOW), 1_793_994_925_343);
        assert_eq!(parse_chapter_date("2 года", NOW), 1_733_514_925_343);
    }

    #[test]
    fn unknown_text_is_zero() {
        assert_eq!(parse_chapter_date("", NOW), 0);
        assert_eq!(parse_chapter_date("вчера", NOW), 0);
        assert_eq!(parse_chapter_date("давно дней", NOW), 0);
    }
}
