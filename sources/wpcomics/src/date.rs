use chrono::{
    DateTime, Datelike, Duration, FixedOffset, Local, Months, NaiveDate, NaiveDateTime, TimeZone,
    Utc,
};

use crate::sites::{Quirk, Site};

pub(crate) fn parse_api_date(raw: &str, site: &Site) -> i64 {
    let trimmed = raw.trim();
    let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S") else {
        return 0;
    };
    naive_to_millis(naive, site.date_zone_offset_secs)
}

pub(crate) fn parse_blkomik_date(raw: &str, now_ms: i64) -> i64 {
    let Some(amount) = first_number(raw) else {
        return 0;
    };
    let lower = raw.to_lowercase();
    let now = DateTime::from_timestamp_millis(now_ms).unwrap_or_else(Utc::now);
    let dt = if lower.contains("detik") {
        now - Duration::seconds(amount)
    } else if lower.contains("menit") {
        now - Duration::minutes(amount)
    } else if lower.contains("jam") {
        now - Duration::hours(amount)
    } else if lower.contains("hari") {
        now - Duration::days(amount)
    } else if lower.contains("minggu") {
        now - Duration::weeks(amount)
    } else if lower.contains("bulan") {
        subtract_months(now, amount)
    } else if lower.contains("tahun") {
        subtract_months(now, amount.saturating_mul(12))
    } else {
        return 0;
    };
    dt.timestamp_millis()
}

pub(crate) fn parse_date(raw: &str, now_ms: i64, site: &Site) -> i64 {
    if site.has_quirk(Quirk::BlKomikStatusAndSort) {
        return parse_blkomik_date(raw, now_ms);
    }
    let gmt_offset = site.gmt_offset.as_str();
    let offset_secs = site.date_zone_offset_secs;
    let doc_truyen_3q_style = site.has_quirk(Quirk::DocTruyen3QStyle);
    let raw18_style = site.has_quirk(Quirk::Raw18DetailsAndStatus);
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return 0;
    }
    if is_relative(trimmed) {
        return parse_relative(trimmed, now_ms);
    }
    if raw18_style && let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return dt.timestamp_millis();
    }
    let candidate = if gmt_offset.is_empty() {
        trimmed.rsplit(' ').next().unwrap_or(trimmed).to_owned()
    } else {
        format!("{trimmed} {gmt_offset}")
    };
    let with_year = if has_year(&candidate) {
        candidate
    } else {
        let delimiter = if candidate.contains('-') {
            '-'
        } else if candidate.contains('.') {
            '.'
        } else {
            '/'
        };
        let year = DateTime::from_timestamp_millis(now_ms)
            .unwrap_or_else(Utc::now)
            .year()
            % 100;
        format!("{candidate}{delimiter}{year:02}")
    };
    if doc_truyen_3q_style {
        return parse_dd_mm_yyyy(&with_year, offset_secs);
    }
    if let Ok(dt) = DateTime::parse_from_str(&with_year, "%H:%M - %d/%m/%Y %z") {
        return dt.timestamp_millis();
    }
    if let Ok(dt) = DateTime::parse_from_str(&with_year, "%H:%M - %d/%m/%y %z") {
        return dt.timestamp_millis();
    }
    if let Ok(date) = NaiveDate::parse_from_str(&with_year, "%m/%d/%Y") {
        return naive_date_to_millis(date, offset_secs);
    }
    parse_dd_mm_yyyy(&with_year, offset_secs)
}

fn parse_dd_mm_yyyy(text: &str, offset_secs: Option<i32>) -> i64 {
    for fmt in ["%d-%m-%Y", "%d-%m-%y", "%d/%m/%Y", "%d/%m/%y"] {
        if let Ok(date) = NaiveDate::parse_from_str(text, fmt) {
            return naive_date_to_millis(date, offset_secs);
        }
    }
    0
}

fn is_relative(text: &str) -> bool {
    let lower = text.to_lowercase();
    ["ago", "trước", "前"]
        .iter()
        .any(|word| lower.contains(word))
}

fn parse_relative(text: &str, now_ms: i64) -> i64 {
    let Some(amount) = first_number(text) else {
        return 0;
    };
    let lower = text.to_lowercase();
    let now = DateTime::from_timestamp_millis(now_ms).unwrap_or_else(Utc::now);
    let dt = if contains_any(&lower, &["year", "năm", "年"]) {
        subtract_months(now, amount.saturating_mul(12))
    } else if contains_any(&lower, &["month", "tháng", "月"]) {
        subtract_months(now, amount)
    } else if contains_any(&lower, &["day", "ngày", "日"]) {
        now - Duration::days(amount)
    } else if contains_any(&lower, &["week", "tuần", "週間"]) {
        now - Duration::weeks(amount)
    } else if contains_any(&lower, &["hour", "giờ", "時間"]) {
        now - Duration::hours(amount)
    } else if contains_any(&lower, &["minute", "phút", "分"]) {
        now - Duration::minutes(amount)
    } else if contains_any(&lower, &["second", "giây"]) {
        now - Duration::seconds(amount)
    } else {
        now
    };
    dt.timestamp_millis()
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

fn first_number(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let rest = &text[start..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse::<i64>().ok()
}

fn has_year(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes.get(i).is_some_and(u8::is_ascii_digit) {
            let start = i;
            while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            if i < bytes.len() && matches!(bytes.get(i), Some(b'-' | b'/' | b'.')) {
                i += 1;
                let mid = i;
                while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                    i += 1;
                }
                if i > mid && i < bytes.len() && matches!(bytes.get(i), Some(b'-' | b'/' | b'.')) {
                    i += 1;
                    let year_start = i;
                    while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                        i += 1;
                    }
                    if i - year_start >= 2 && start < mid {
                        return true;
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    false
}

fn subtract_months(now: DateTime<Utc>, months: i64) -> DateTime<Utc> {
    let Ok(m) = u32::try_from(months) else {
        return now;
    };
    now.checked_sub_months(Months::new(m)).unwrap_or(now)
}

fn naive_date_to_millis(date: NaiveDate, offset_secs: Option<i32>) -> i64 {
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    naive_to_millis(naive, offset_secs)
}

fn naive_to_millis(naive: NaiveDateTime, offset_secs: Option<i32>) -> i64 {
    if let Some(offset) = offset_secs.and_then(FixedOffset::east_opt) {
        return offset
            .from_local_datetime(&naive)
            .earliest()
            .map_or(0, |dt| dt.timestamp_millis());
    }
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map_or(0, |dt| dt.timestamp_millis())
}
