use chrono::{Local, NaiveDate, TimeZone};

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

pub(crate) fn parse_list_date(raw: Option<&str>) -> i64 {
    raw.and_then(parse_fields)
        .and_then(|(year, month, day)| NaiveDate::from_ymd_opt(year, month, day))
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn parse_fields(text: &str) -> Option<(i32, u32, u32)> {
    let mut rest = text.trim();
    let mut day = 1;
    let bytes = rest.as_bytes();
    if bytes.len() >= 3
        && bytes.first()?.is_ascii_digit()
        && bytes.get(1)?.is_ascii_digit()
        && *bytes.get(2)? == b' '
    {
        day = rest.get(..2)?.parse().ok()?;
        rest = rest.get(3..)?;
    }
    let month = month_index(rest.get(..3)?)?;
    rest = rest.get(3..)?;
    let rest = rest.strip_prefix(' ')?;
    let year = match rest.len() {
        4 if rest.bytes().all(|byte| byte.is_ascii_digit()) => rest.parse().ok()?,
        2 if rest.bytes().all(|byte| byte.is_ascii_digit()) => 2000 + rest.parse::<i32>().ok()?,
        _ => return None,
    };
    Some((year, month, day))
}

fn month_index(name: &str) -> Option<u32> {
    MONTHS
        .iter()
        .position(|month| *month == name)
        .and_then(|index| u32::try_from(index + 1).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_list_date_format() {
        assert_eq!(parse_fields("Nov 26"), Some((2026, 11, 1)));
        assert_eq!(parse_fields("Oct 26"), Some((2026, 10, 1)));
        assert_eq!(parse_fields("04 Dec 26"), Some((2026, 12, 4)));
        assert_eq!(parse_fields("06 Oct 2026"), Some((2026, 10, 6)));
        assert_eq!(parse_fields("Oct 2026"), Some((2026, 10, 1)));
    }

    #[test]
    fn rejects_everything_else() {
        assert_eq!(parse_fields("Nov"), None);
        assert_eq!(parse_fields("nov 26"), None);
        assert_eq!(parse_fields("Nov. 26"), None);
        assert_eq!(parse_fields("January 26"), None);
        assert_eq!(parse_fields("1 Nov 26"), None);
        assert_eq!(parse_fields("26 Nov"), None);
        assert_eq!(parse_fields("Nov 26 2026"), None);
        assert_eq!(parse_fields(""), None);
        assert_eq!(parse_list_date(None), 0);
    }

    #[test]
    fn resolves_to_local_midnight() -> Result<(), Box<dyn std::error::Error>> {
        let local = Local
            .with_ymd_and_hms(2026, 11, 1, 0, 0, 0)
            .earliest()
            .ok_or("local midnight exists")?;
        assert_eq!(parse_list_date(Some("Nov 26")), local.timestamp_millis());
        Ok(())
    }
}
