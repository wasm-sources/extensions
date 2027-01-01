use std::collections::HashMap;

use base64::Engine;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{SChapter, SManga, SourceError};
use scraper::{ElementRef, Html};
use url::Url;

use crate::html::{abs_url, attr_or_null, jsoup_text, selector, strip_domain, whole_text};

const GRID: usize = 3;
const ONGOING: i32 = 1;

pub(crate) fn parse_details(
    document: &Html,
    base: &Url,
    mut manga: SManga,
) -> Result<SManga, SourceError> {
    let hero = document
        .select(&selector("section.manga-hero")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing section.manga-hero".to_owned()))?;
    let title = hero
        .select(&selector("h1.manga-title")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing h1.manga-title".to_owned()))?;
    manga.title = Some(jsoup_text(title));
    manga.thumbnail_url = hero
        .select(&selector(".cover img")?)
        .next()
        .and_then(|image| cover_url(base, image));
    manga.status = match hero.select(&selector(".status-pill")?).next() {
        Some(pill)
            if matches!(
                jsoup_text(pill).to_lowercase().as_str(),
                "ongoing" | "on-going"
            ) =>
        {
            ONGOING
        }
        _ => 0,
    };
    manga.description = description(hero)?;
    manga.initialized = true;
    Ok(manga)
}

fn description(hero: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let paragraphs: Vec<String> = hero
        .select(&selector(".manga-summary p")?)
        .map(|paragraph| {
            whole_text(paragraph)
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|paragraph| !paragraph.is_empty())
        .collect();
    let joined = paragraphs.join("\n\n");
    Ok((!joined.is_empty()).then_some(joined))
}

pub(crate) fn parse_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    document
        .select(&selector("div.chapter-list div.chapter-row")?)
        .map(|row| {
            let link = row
                .select(&selector("a")?)
                .next()
                .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
            let modified = row.select(&selector("time")?).next().map_or(0, |time| {
                let text = jsoup_text(time);
                parse_date(Some(text.as_str()))
            });
            Ok(SChapter {
                url: strip_domain(&abs_url(base, link, "href")),
                name: jsoup_text(link),
                date_upload: modified,
                ..SChapter::default()
            })
        })
        .collect()
}

pub(crate) fn cover_url(base: &Url, image: ElementRef<'_>) -> Option<String> {
    if let Some(srcset) = attr_or_null(image, "srcset") {
        let mut best: Option<&str> = None;
        let mut best_weight = i32::MIN;
        for entry in srcset.split(", ") {
            let weight = srcset_weight(entry);
            if best.is_none() || weight > best_weight {
                best = Some(entry);
                best_weight = weight;
            }
        }
        if let Some(entry) = best {
            return Some(before_last_space(entry).to_owned());
        }
    }
    attr_or_null(image, "src").map(|src| base.join(src).map_or_default(Into::into))
}

fn srcset_weight(entry: &str) -> i32 {
    let descriptor = entry.rsplit(' ').next().unwrap_or(entry);
    descriptor
        .strip_suffix('w')
        .unwrap_or(descriptor)
        .parse::<i32>()
        .unwrap_or(0)
}

fn before_last_space(entry: &str) -> &str {
    entry.rfind(' ').map_or(entry, |index| &entry[..index])
}

pub(crate) fn decode_reader_state(state: &str) -> Result<HashMap<String, String>, SourceError> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(state)
        .map_err(|error| SourceError::Other(format!("invalid reader state: {error}")))?;
    let key = bytes
        .get(1..33)
        .ok_or_else(|| SourceError::Other("reader state is truncated".to_owned()))?;
    let mut payload: Vec<u8> = bytes
        .get(33..)
        .ok_or_else(|| SourceError::Other("invalid bytes index".to_owned()))?
        .to_vec();
    for (index, byte) in payload.iter_mut().enumerate() {
        *byte ^= *key
            .get(index % key.len())
            .ok_or_else(|| SourceError::Other("invalid key index".to_owned()))?;
    }
    payload.reverse();

    let count = read_int_le(&payload, 0)?;
    if count < 0 {
        return Err(SourceError::Other("reader state is truncated".to_owned()));
    }
    let mut offset = 4;
    let mut images = HashMap::new();
    for _ in 0..count {
        let id = hex(payload.get(offset..offset + 8).ok_or_else(truncated)?);
        let length = read_int_le(&payload, offset + 8)?;
        offset += 12;
        let length = usize::try_from(length).map_err(|_error| truncated())?;
        let raw = payload.get(offset..offset + length).ok_or_else(truncated)?;
        let url = String::from_utf8_lossy(raw);
        offset += length;
        let order_bytes = payload.get(offset..offset + 5).ok_or_else(truncated)?;
        offset += 5;
        let url = with_fragment(&url, order_bytes)?;
        images.insert(id, url);
    }
    Ok(images)
}

fn truncated() -> SourceError {
    SourceError::Other("reader state is truncated".to_owned())
}

fn read_int_le(payload: &[u8], offset: usize) -> Result<i32, SourceError> {
    let bytes = payload.get(offset..offset + 4).ok_or_else(truncated)?;
    let mut value = [0u8; 4];
    value.copy_from_slice(bytes);
    Ok(i32::from_le_bytes(value))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _formatted = std::fmt::Write::write_fmt(&mut out, format_args!("{byte:02x}"));
        out
    })
}

fn with_fragment(raw: &str, order: &[u8]) -> Result<String, SourceError> {
    let mut url = Url::parse(raw)
        .map_err(|error| SourceError::Other(format!("invalid image url {raw}: {error}")))?;
    let order = (0..GRID * GRID)
        .map(|index| {
            let byte = order.get(index / 2).copied().unwrap_or_default();
            if index % 2 == 0 {
                byte >> 4
            } else {
                byte & 0xF
            }
        })
        .map(|nibble| nibble.to_string())
        .collect::<Vec<_>>()
        .join(",");
    url.set_fragment(Some(&order));
    Ok(url.into())
}

pub(crate) fn parse_date(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    let mut parts = text.split_whitespace();
    let (Some(month), Some(day), Some(year)) = (parts.next(), parts.next(), parts.next()) else {
        return 0;
    };
    let Some(month) = month_number(month) else {
        return 0;
    };
    let day = day.trim_end_matches(',');
    let (Ok(day), Ok(year)) = (day.parse::<u32>(), year.parse::<i32>()) else {
        return 0;
    };
    let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|local| Local.from_local_datetime(&local).earliest())
        .map_or(0, |instant| instant.timestamp_millis())
}

fn month_number(name: &str) -> Option<u32> {
    const MONTHS: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    let lower = name.to_lowercase();
    MONTHS
        .iter()
        .position(|month| *month == lower)
        .and_then(|index| u32::try_from(index + 1).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_parsed_as_local_midnight() {
        let date = parse_date(Some("November 29, 2026"));
        let local = Local.timestamp_millis_opt(date).unwrap();
        assert_eq!(
            local.date_naive(),
            NaiveDate::from_ymd_opt(2026, 11, 29).unwrap()
        );
        assert_eq!(local.time(), chrono::NaiveTime::MIN);
    }

    #[test]
    fn unparsable_dates_are_zero() {
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("November 2026")), 0);
        assert_eq!(parse_date(Some("Nov 29, 2026")), 0);
    }

    #[test]
    fn srcset_picks_the_widest_entry_and_keeps_ties_first() {
        assert_eq!(srcset_weight("https://x/a.jpg 320w"), 320);
        assert_eq!(srcset_weight("https://x/a.jpg"), 0);
        assert_eq!(before_last_space("https://x/a.jpg 320w"), "https://x/a.jpg");
        assert_eq!(before_last_space("https://x/a.jpg"), "https://x/a.jpg");
    }

    #[test]
    fn reader_state_rejects_short_payloads() {
        assert!(decode_reader_state("AAAA").is_err());
    }
}
