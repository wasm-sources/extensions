use chrono::{DateTime, Days, Months, NaiveDate, TimeDelta, Utc};
use regex::Regex;
use std::sync::LazyLock;

static AMOUNT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\d+").ok());

const DUALS: [(&str, &str); 7] = [
    ("ثانيتين", "2 ثوان"),
    ("دقيقتين", "2 دقائق"),
    ("ساعتين", "2 ساعات"),
    ("يومين", "2 أيام"),
    ("أسبوعين", "2 أسابيع"),
    ("شهرين", "2 أشهر"),
    ("سنتين", "2 سنوات"),
];

const UNITS: [&[&str]; 7] = [
    &["year", "año", "ano", "năm", "yıl", "سنة", "سنوات", "ปี"],
    &["month", "mes", "tháng", "ay", "شهر", "أشهر", "شهور", "เดือน"],
    &[
        "week",
        "semana",
        "tuần",
        "hafta",
        "أسبوع",
        "أسابيع",
        "สัปดาห์",
    ],
    &[
        "day",
        "día",
        "dia",
        "jour",
        "hari",
        "gün",
        "ngày",
        "giorni",
        "أيام",
        "天",
        "วัน",
    ],
    &[
        "hour",
        "hora",
        "heure",
        "jam",
        "saat",
        "giờ",
        "ore",
        "ساعة",
        "ساعات",
        "小时",
        "ชั่วโมง",
    ],
    &[
        "minute",
        "minuto",
        "min",
        "menit",
        "dakika",
        "phút",
        "دقيقة",
        "دقائق",
        "นาที",
    ],
    &[
        "second",
        "segundo",
        "sec",
        "detik",
        "saniye",
        "giây",
        "ثانية",
        "ثوان",
        "วินาที",
    ],
];

fn is_letter_or_mark(c: char) -> bool {
    c.is_alphabetic()
        || matches!(
            c,
            '\u{0300}'..='\u{036F}'
                | '\u{0E31}'
                | '\u{0E34}'..='\u{0E3A}'
                | '\u{0E47}'..='\u{0E4E}'
        )
}

fn starts_with_any(value: &str, options: &[&str]) -> bool {
    options.iter().any(|option| value.starts_with(option))
}

fn midnight(date: NaiveDate) -> Option<i64> {
    Some(date.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis())
}

fn relative(value: &str, clock: i64) -> Option<i64> {
    let mut normalized = value.to_lowercase();
    for (dual, replacement) in DUALS {
        normalized = normalized.replace(dual, replacement);
    }
    let now = DateTime::<Utc>::from_timestamp_millis(clock)?;
    if starts_with_any(&normalized, &["today", "hoje", "hoy"]) {
        return midnight(now.date_naive());
    }
    if starts_with_any(&normalized, &["yesterday", "ontem", "ayer", "يوم واحد"]) {
        return midnight(now.date_naive().checked_sub_days(Days::new(1))?);
    }
    let amount = AMOUNT
        .as_ref()?
        .find(&normalized)?
        .as_str()
        .parse::<i64>()
        .ok()?;
    let unit = UNITS.iter().position(|words| {
        words.iter().any(|word| {
            normalized.match_indices(word).any(|(i, _)| {
                !normalized[..i]
                    .chars()
                    .next_back()
                    .is_some_and(is_letter_or_mark)
            })
        })
    })?;
    let date = match unit {
        0 => now.checked_sub_months(Months::new(u32::try_from(amount.checked_mul(12)?).ok()?)),
        1 => now.checked_sub_months(Months::new(u32::try_from(amount).ok()?)),
        _ => now.checked_sub_signed(TimeDelta::try_seconds(
            amount.checked_mul(*[604_800, 86_400, 3_600, 60, 1].get(unit.checked_sub(2)?)?)?,
        )?),
    }?;
    Some(date.timestamp_millis())
}

const EN: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

const LOCALIZED_MONTHS: [(&str, [&str; 12]); 10] = [
    (
        "ar",
        [
            "يناير",
            "فبراير",
            "مارس",
            "أبريل",
            "مايو",
            "يونيو",
            "يوليو",
            "أغسطس",
            "سبتمبر",
            "أكتوبر",
            "نوفمبر",
            "ديسمبر",
        ],
    ),
    (
        "es",
        [
            "enero",
            "febrero",
            "marzo",
            "abril",
            "mayo",
            "junio",
            "julio",
            "agosto",
            "septiembre",
            "octubre",
            "noviembre",
            "diciembre",
        ],
    ),
    (
        "fr",
        [
            "janvier",
            "février",
            "mars",
            "avril",
            "mai",
            "juin",
            "juillet",
            "août",
            "septembre",
            "octobre",
            "novembre",
            "décembre",
        ],
    ),
    (
        "pt",
        [
            "janeiro",
            "fevereiro",
            "março",
            "abril",
            "maio",
            "junho",
            "julho",
            "agosto",
            "setembro",
            "outubro",
            "novembro",
            "dezembro",
        ],
    ),
    (
        "tr",
        [
            "Ocak", "Şubat", "Mart", "Nisan", "Mayıs", "Haziran", "Temmuz", "Ağustos", "Eylül",
            "Ekim", "Kasım", "Aralık",
        ],
    ),
    (
        "id",
        [
            "Januari",
            "Februari",
            "Maret",
            "April",
            "Mei",
            "Juni",
            "Juli",
            "Agustus",
            "September",
            "Oktober",
            "November",
            "Desember",
        ],
    ),
    (
        "th",
        [
            "มกราคม",
            "กุมภาพันธ์",
            "มีนาคม",
            "เมษายน",
            "พฤษภาคม",
            "มิถุนายน",
            "กรกฎาคม",
            "สิงหาคม",
            "กันยายน",
            "ตุลาคม",
            "พฤศจิกายน",
            "ธันวาคม",
        ],
    ),
    (
        "vi",
        [
            "tháng 1",
            "tháng 2",
            "tháng 3",
            "tháng 4",
            "tháng 5",
            "tháng 6",
            "tháng 7",
            "tháng 8",
            "tháng 9",
            "tháng 10",
            "tháng 11",
            "tháng 12",
        ],
    ),
    (
        "it",
        [
            "gennaio",
            "febbraio",
            "marzo",
            "aprile",
            "maggio",
            "giugno",
            "luglio",
            "agosto",
            "settembre",
            "ottobre",
            "novembre",
            "dicembre",
        ],
    ),
    (
        "ro",
        [
            "ianuarie",
            "februarie",
            "martie",
            "aprilie",
            "mai",
            "iunie",
            "iulie",
            "august",
            "septembrie",
            "octombrie",
            "noiembrie",
            "decembrie",
        ],
    ),
];

fn localized_months(locale: &str) -> Option<[&'static str; 12]> {
    LOCALIZED_MONTHS
        .iter()
        .find_map(|(key, months)| (*key == locale).then_some(*months))
}

fn normalize_month(input: &str, locale: &str, short: bool) -> String {
    let lang = locale.split('-').next().unwrap_or(locale);
    let Some(months) = localized_months(lang) else {
        return input.to_owned();
    };
    let case_sensitive = (lang == "es" && short) || lang == "it";
    let value = if case_sensitive {
        input.to_owned()
    } else {
        input.to_lowercase()
    };
    for (month, english) in months.into_iter().zip(EN).rev() {
        let needle = if case_sensitive {
            month.to_owned()
        } else {
            month.to_lowercase()
        };
        let short_name: String = needle.chars().take(3).collect();
        if let Some(pos) = value
            .find(&needle)
            .or_else(|| short.then(|| value.find(&short_name)).flatten())
        {
            let len = if value[pos..].starts_with(&needle) {
                needle.len()
            } else {
                short_name.len()
            };
            let rest = &value[pos + len..];
            let rest = if short {
                rest.strip_prefix('.').unwrap_or(rest)
            } else {
                rest
            };
            let replacement = if short { &english[..3] } else { english };
            return format!("{}{replacement}{rest}", &value[..pos]);
        }
    }
    if case_sensitive {
        return String::new();
    }
    input.to_owned()
}

fn chrono_pattern(pattern: &str) -> String {
    let mut out = String::new();
    let mut chars = pattern.chars().peekable();
    let mut literal = false;
    while let Some(ch) = chars.next() {
        if ch == '\'' {
            literal = !literal;
            continue;
        }
        if literal || !matches!(ch, 'd' | 'M' | 'y' | 'u') {
            out.push(ch);
            continue;
        }
        let mut count = 1;
        while chars.next_if_eq(&ch).is_some() {
            count += 1;
        }
        out.push_str(match (ch, count) {
            ('d', _) => "%d",
            ('M', 3) => "%b",
            ('M', 4..) => "%B",
            ('M', _) => "%m",
            (_, 2) => "%y",
            _ => "%Y",
        });
    }
    out
}

pub(crate) fn parse(input: &str, pattern: &str, locale: &str, now: i64) -> i64 {
    relative(input, now)
        .or_else(|| {
            let input = normalize_month(
                input,
                locale,
                pattern.contains("MMM") && !pattern.contains("MMMM"),
            );
            let pattern = chrono_pattern(pattern);
            if pattern.contains("%y") {
                let pattern = pattern.replace("%y", "%Y");
                let base = input.as_str();
                let year_pos = if pattern.starts_with("%Y") {
                    0
                } else {
                    base.len().checked_sub(2)?
                };
                if base
                    .get(year_pos..year_pos + 2)?
                    .bytes()
                    .all(|ch| ch.is_ascii_digit())
                {
                    let expanded = format!("{}20{}", &base[..year_pos], &base[year_pos..]);
                    return midnight(NaiveDate::parse_from_str(&expanded, &pattern).ok()?);
                }
            }
            midnight(NaiveDate::parse_from_str(input.trim(), &pattern).ok()?)
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_calendar_relative_and_local_dates() {
        let now = DateTime::parse_from_rfc3339("2026-12-05T17:00:00Z")
            .unwrap()
            .timestamp_millis();
        assert_eq!(parse("يومين", "MMMM d, yyyy", "en", now), now - 172_800_000);
        assert_eq!(
            parse("August 20, 2026", "MMMM d, yyyy", "en", now),
            1_787_184_000_000
        );
        assert_eq!(
            parse(
                "20 de agosto de 2026",
                "dd 'de' MMMM 'de' yyyy",
                "pt-BR",
                now
            ),
            1_787_184_000_000
        );
        assert_eq!(parse("08/20/79", "MM/dd/yy", "en", now), 3_459_715_200_000);
    }
}
