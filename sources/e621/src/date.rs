const SECONDS_PER_DAY: i64 = 86_400;

#[must_use]
pub(crate) fn parse_instant(date: &str) -> i64 {
    let Some((date_part, time_part)) = date.split_once('T') else {
        return 0;
    };
    let mut date_fields = date_part.split('-');
    let (Some(year), Some(month), Some(day)) = (
        date_fields
            .next()
            .and_then(|value| value.parse::<i64>().ok()),
        date_fields
            .next()
            .and_then(|value| value.parse::<u32>().ok()),
        date_fields
            .next()
            .and_then(|value| value.parse::<u32>().ok()),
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
    let split = time_part.rfind(['+', '-'])?;
    let (clock, offset) = time_part.split_at(split);
    Some((clock, parse_offset(offset)?))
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

fn fraction_millis(fraction: &str) -> i64 {
    let digits: String = fraction.chars().take(3).collect();
    if !digits.chars().all(|digit| digit.is_ascii_digit()) {
        return 0;
    }
    format!("{digits:0<3}").parse::<i64>().unwrap_or(0)
}

fn to_millis(year: i64, month: u32, day: u32, seconds_of_day: i64, offset_minutes: i64) -> i64 {
    if month == 0 || month > 12 || day == 0 || day > 31 {
        return 0;
    }
    (days_from_civil(year, month, day) * SECONDS_PER_DAY + seconds_of_day - offset_minutes * 60)
        * 1000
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
    fn parses_pool_timestamps() {
        assert_eq!(
            parse_instant("2026-07-13T18:35:12.248-04:00"),
            1_783_982_112_248
        );
        assert_eq!(parse_instant("2026-07-13T22:35:12Z"), 1_783_982_112_000);
        assert_eq!(parse_instant("2026-07-13"), 0);
        assert_eq!(parse_instant("nonsense"), 0);
    }
}
