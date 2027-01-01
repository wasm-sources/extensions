const HOST_OFFSET_MS: i64 = 7 * 3_600_000;

pub(crate) fn parse_chapter_date(raw: Option<&str>) -> i64 {
    let Some(text) = raw else {
        return 0;
    };
    let Some((date, time)) = text.trim().split_once(' ') else {
        return 0;
    };
    let Some((year, month, day)) = parse_date_part(date) else {
        return 0;
    };
    let Some((hour, minute, second)) = parse_time_part(time) else {
        return 0;
    };
    let seconds = days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60 + second;
    seconds * 1000 - HOST_OFFSET_MS
}

fn parse_date_part(part: &str) -> Option<(i64, i64, i64)> {
    let mut fields = part.split('-');
    let year = fields.next()?.parse().ok()?;
    let month = fields.next()?.parse().ok()?;
    let day = fields.next()?.parse().ok()?;
    if fields.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some((year, month, day))
}

fn parse_time_part(part: &str) -> Option<(i64, i64, i64)> {
    let mut fields = part.split(':');
    let hour = fields.next()?.parse().ok()?;
    let minute = fields.next()?.parse().ok()?;
    let second = fields.next()?.parse().ok()?;
    if fields.next().is_some() || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    Some((hour, minute, second))
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = (month + 9) % 12;
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_site_timestamp_in_its_local_zone() {
        assert_eq!(
            parse_chapter_date(Some("2020-02-29 23:59:59")),
            1_582_995_599_000
        );
        assert_eq!(
            parse_chapter_date(Some("2021-01-01 00:00:00")),
            1_609_434_000_000
        );
    }

    #[test]
    fn rejects_malformed_timestamps() {
        assert_eq!(parse_chapter_date(None), 0);
        assert_eq!(parse_chapter_date(Some("2022-03-21")), 0);
        assert_eq!(parse_chapter_date(Some("2022-13-21 12:00:00")), 0);
        assert_eq!(parse_chapter_date(Some("2022-03-21 24:00:00")), 0);
        assert_eq!(parse_chapter_date(Some("2022-03-21 12:00")), 0);
    }
}
