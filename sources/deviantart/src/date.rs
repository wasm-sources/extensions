const SECONDS_PER_DAY: i64 = 86_400;

#[must_use]
pub(crate) fn parse_rfc1123(date: &str) -> i64 {
    let Some((_, rest)) = date.split_once(", ") else {
        return 0;
    };
    let mut fields = rest.split_whitespace();
    let (Some(day), Some(month), Some(year), Some(time), Some(zone)) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    ) else {
        return 0;
    };
    let (Some(day), Some(month), Some(year)) = (
        day.parse::<u32>().ok(),
        month_number(month),
        year.parse::<i64>().ok(),
    ) else {
        return 0;
    };
    let (Some(seconds_of_day), Some(offset_minutes)) = (time_of_day(time), zone_offset(zone))
    else {
        return 0;
    };
    to_millis(year, month, day, seconds_of_day, offset_minutes)
}

#[must_use]
pub(crate) fn parse_iso_offset(date: &str) -> i64 {
    let Some((date_part, time_part)) = date.split_once('T') else {
        return 0;
    };
    let mut date_fields = date_part.split('-');
    let (Some(year), Some(month), Some(day)) = (
        date_fields.next().and_then(|v| v.parse::<i64>().ok()),
        date_fields.next().and_then(|v| v.parse::<u32>().ok()),
        date_fields.next().and_then(|v| v.parse::<u32>().ok()),
    ) else {
        return 0;
    };
    if date_fields.next().is_some() {
        return 0;
    }
    let Some((clock, offset_minutes)) = split_offset(time_part) else {
        return 0;
    };
    let (clock, fraction) = clock.split_once('.').unwrap_or((clock, ""));
    let Some(seconds_of_day) = time_of_day(clock) else {
        return 0;
    };
    to_millis(year, month, day, seconds_of_day, offset_minutes) + fraction_millis(fraction)
}

fn fraction_millis(fraction: &str) -> i64 {
    let digits: String = fraction.chars().take(3).collect();
    if !digits.chars().all(|digit| digit.is_ascii_digit()) {
        return 0;
    }
    format!("{digits:0<3}").parse::<i64>().unwrap_or(0)
}

fn time_of_day(clock: &str) -> Option<i64> {
    let mut fields = clock.split(':');
    let hour = fields.next()?.parse::<i64>().ok()?;
    let minute = fields.next()?.parse::<i64>().ok()?;
    let second = fields.next()?.parse::<i64>().ok()?;
    if fields.next().is_some() || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    Some(hour * 3600 + minute * 60 + second)
}

fn split_offset(time_part: &str) -> Option<(&str, i64)> {
    if let Some(clock) = time_part.strip_suffix('Z') {
        return Some((clock, 0));
    }
    let index = time_part.rfind(['+', '-'])?;
    let (clock, offset) = time_part.split_at(index);
    Some((clock, parse_offset(offset)?))
}

fn zone_offset(zone: &str) -> Option<i64> {
    if zone.starts_with('+') || zone.starts_with('-') {
        return parse_offset(zone);
    }
    let hours = match zone.to_ascii_uppercase().as_str() {
        "UTC" | "GMT" | "UT" | "Z" => 0,
        "ADT" => -3,
        "AST" | "EDT" | "COT" => -4,
        "EST" | "CDT" => -5,
        "CST" | "MDT" => -6,
        "MST" | "PDT" => -7,
        "PST" | "AKDT" => -8,
        "AKST" => -9,
        "HST" => -10,
        _ => return None,
    };
    Some(hours * 60)
}

fn parse_offset(raw: &str) -> Option<i64> {
    let sign = match raw.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let digits = raw.get(1..)?;
    let (hours, minutes) = if let Some((hours, minutes)) = digits.split_once(':') {
        (hours, minutes)
    } else if digits.len() == 4 {
        digits.split_at(2)
    } else if digits.len() <= 2 {
        (digits, "0")
    } else {
        return None;
    };
    let hours = hours.parse::<i64>().ok()?;
    let minutes = minutes.parse::<i64>().ok()?;
    if minutes > 59 {
        return None;
    }
    Some(sign * (hours * 60 + minutes))
}

fn month_number(name: &str) -> Option<u32> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let lower = name.to_ascii_lowercase();
    let index = MONTHS.iter().position(|month| *month == lower)?;
    u32::try_from(index).ok().map(|index| index + 1)
}

fn to_millis(year: i64, month: u32, day: u32, seconds_of_day: i64, offset_minutes: i64) -> i64 {
    if month == 0 || month > 12 || day == 0 || day > 31 {
        return 0;
    }
    let days = days_from_civil(year, month, day);
    (days * SECONDS_PER_DAY + seconds_of_day - offset_minutes * 60) * 1000
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let shifted_month = i64::from((month + 9) % 12);
    let day_of_year = (153 * shifted_month + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rss_pub_dates() {
        assert_eq!(
            parse_rfc1123("Sun, 09 Mar 2025 15:26:53 GMT"),
            1_741_534_013_000
        );
        assert_eq!(parse_rfc1123("garbage"), 0);
        assert_eq!(parse_rfc1123("Tue, 21 Foo 2026 12:04:55 PDT"), 0);
        assert_eq!(parse_rfc1123("Tue, 21 Jul 2026 12:04:55 XYZ"), 0);
    }

    #[test]
    fn parses_iso_offset_dates() {
        assert_eq!(
            parse_iso_offset("2025-03-09T23:26:53+08:00"),
            1_741_534_013_000
        );
        assert_eq!(
            parse_iso_offset("2025-03-09T15:26:53.123Z"),
            1_741_534_013_123
        );
        assert_eq!(parse_iso_offset("2025-03-09T15:26:53Z"), 1_741_534_013_000);
        assert_eq!(parse_iso_offset("2026-07-21T19:04:55"), 0);
        assert_eq!(parse_iso_offset("2026-07-21"), 0);
    }
}
