const BANGKOK_OFFSET_SECONDS: i64 = 7 * 3600;

pub(crate) fn to_epoch_millis(text: &str) -> i64 {
    if text.trim().is_empty() {
        return 0;
    }
    let instant =
        chrono::DateTime::parse_from_rfc3339(text).map_or(0, |value| value.timestamp_millis());
    if instant != 0 {
        return instant;
    }
    chrono::NaiveDateTime::parse_from_str(text.trim(), "%Y-%m-%d %H:%M:%S").map_or(0, |naive| {
        (naive.and_utc().timestamp() - BANGKOK_OFFSET_SECONDS) * 1000
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_instants_first_and_falls_back_to_bangkok_walls() {
        assert_eq!(
            to_epoch_millis("2025-12-01T10:00:00.000Z"),
            1_764_583_200_000
        );
        assert_eq!(to_epoch_millis("2025-12-01 17:00:00"), 1_764_583_200_000);
        assert_eq!(to_epoch_millis(""), 0);
        assert_eq!(to_epoch_millis("   "), 0);
        assert_eq!(to_epoch_millis("yesterday"), 0);
    }
}
