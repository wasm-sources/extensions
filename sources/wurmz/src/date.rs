use chrono::{DateTime, FixedOffset, Months, NaiveDate, TimeZone};

const SITE_OFFSET_SECONDS: i32 = 7 * 3600;
const MONTHS: [(&str, u32); 12] = [
    ("jan", 1),
    ("feb", 2),
    ("mar", 3),
    ("apr", 4),
    ("mei", 5),
    ("jun", 6),
    ("jul", 7),
    ("agu", 8),
    ("sep", 9),
    ("okt", 10),
    ("nov", 11),
    ("des", 12),
];

fn zone() -> Option<FixedOffset> {
    FixedOffset::east_opt(SITE_OFFSET_SECONDS)
}

fn local(instant_ms: i64) -> Option<DateTime<FixedOffset>> {
    zone().and_then(|offset| offset.timestamp_millis_opt(instant_ms).single())
}

fn first_number(text: &str) -> Option<i64> {
    let digits: String = text
        .chars()
        .skip_while(|character| !character.is_ascii_digit())
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse::<i64>().ok()
}

fn months(count: i64) -> Months {
    Months::new(u32::try_from(count).unwrap_or(u32::MAX))
}

fn parse_relative(normalized: &str, now_ms: i64) -> Option<i64> {
    if normalized == "baru saja" || normalized == "just now" {
        return Some(now_ms);
    }
    let amount = first_number(normalized)?;
    let delta = if normalized.contains("detik") || normalized.contains("second") {
        chrono::Duration::seconds(amount)
    } else if normalized.contains("menit") || normalized.contains("minute") {
        chrono::Duration::minutes(amount)
    } else if normalized.contains("jam") || normalized.contains("hour") {
        chrono::Duration::hours(amount)
    } else if normalized.contains("hari") || normalized.contains("day") {
        chrono::Duration::days(amount)
    } else if normalized.contains("minggu") || normalized.contains("week") {
        chrono::Duration::weeks(amount)
    } else if normalized.contains("bulan") || normalized.contains("month") {
        return Some(
            local(now_ms)
                .and_then(|now| now.checked_sub_months(months(amount)))
                .map_or(now_ms, |value| value.timestamp_millis()),
        );
    } else if normalized.contains("tahun") || normalized.contains("year") {
        return Some(
            local(now_ms)
                .and_then(|now| now.checked_sub_months(months(amount.saturating_mul(12))))
                .map_or(now_ms, |value| value.timestamp_millis()),
        );
    } else {
        return None;
    };
    now_ms.checked_sub(delta.num_milliseconds())
}

fn month_number(text: &str) -> Option<u32> {
    let lowered = text.to_lowercase();
    let key: String = lowered.chars().take(3).collect();
    MONTHS
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, month)| *month)
}

#[must_use]
pub(crate) fn parse_day_first(raw: &str) -> Option<i64> {
    let mut parts = raw.split_whitespace();
    let day = parts.next()?.trim().parse::<u32>().ok()?;
    let month = month_number(parts.next()?)?;
    let year = parts.next()?.trim().parse::<i32>().ok()?;
    let midnight = NaiveDate::from_ymd_opt(year, month, day)?.and_hms_opt(0, 0, 0)?;
    zone()?
        .from_local_datetime(&midnight)
        .earliest()
        .map(|value| value.timestamp_millis())
}

#[must_use]
pub(crate) fn parse_date(raw: &str, now_ms: i64) -> i64 {
    parse_relative(&raw.to_lowercase(), now_ms)
        .or_else(|| parse_day_first(raw))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use chrono::Datelike;

    use super::*;

    const NOW: i64 = 1_796_587_316_706;

    #[test]
    fn just_now_is_the_injected_clock() {
        assert_eq!(parse_date("Baru saja", NOW), NOW);
        assert_eq!(parse_date("just now", NOW), NOW);
    }

    #[test]
    fn relative_units_subtract_from_the_clock() {
        assert_eq!(parse_date("2 jam lalu", NOW), NOW - 7_200_000);
        assert_eq!(parse_date("3 hari yang lalu", NOW), NOW - 259_200_000);
        assert_eq!(parse_date("1 minggu lalu", NOW), NOW - 604_800_000);
        assert_eq!(parse_date("5 menit lalu", NOW), NOW - 300_000);
        assert_eq!(parse_date("10 detik lalu", NOW), NOW - 10_000);
    }

    #[test]
    fn an_unknown_unit_falls_back_to_the_day_first_format() {
        assert_eq!(parse_relative("28 nov 2026", NOW), None);
        assert_eq!(parse_day_first("28 Nov 2026"), Some(1_795_798_800_000));
        assert_eq!(parse_date("28 Nov 2026", NOW), 1_795_798_800_000);
    }

    #[test]
    fn months_clamp_the_day_like_a_calendar_add() {
        let march_31 = parse_day_first("31 Mar 2026").unwrap();
        let back = local(march_31)
            .unwrap()
            .checked_sub_months(Months::new(1))
            .unwrap();
        assert_eq!(back.day(), 28);
    }

    #[test]
    fn unparsable_text_is_zero() {
        assert_eq!(parse_date("kemarin", NOW), 0);
        assert_eq!(parse_date("", NOW), 0);
        assert_eq!(parse_day_first("32 Nov 2026"), None);
    }
}
