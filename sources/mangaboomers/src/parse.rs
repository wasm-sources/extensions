use std::fmt::Write as _;

use chrono::{NaiveDateTime, TimeZone};
use chrono_tz::Europe::Prague;
use scraper::Html;

use crate::html::{jsoup_text, parse_selector};

pub(crate) const BASE_URL: &str = "https://manga-boomers.cz";
pub(crate) const READER_PATH: &str = "/read";
pub(crate) const FILTER_HINT: &str = "Tap 'Reset' to load filters";

#[must_use]
pub(crate) fn status_code(translate_state: Option<&str>) -> i32 {
    match translate_state
        .map(str::trim)
        .map(str::to_lowercase)
        .as_deref()
    {
        Some("překládá se") => 1,
        Some("dokončeno") => 2,
        Some("hiatus" | "pozastaveno") => 6,
        Some("zrušeno") => 5,
        _ => 0,
    }
}

#[must_use]
pub(crate) fn resolve_url(base: &str, value: &str) -> Option<String> {
    if value.starts_with("http://") || value.starts_with("https://") {
        return Some(value.to_owned());
    }
    url::Url::parse(base)
        .ok()
        .and_then(|url| url.join(value).ok())
        .map(Into::into)
}

#[must_use]
pub(crate) fn description_from_html(html: &str) -> String {
    let doc = Html::parse_document(html);
    let Ok(paragraph_selector) = parse_selector("p") else {
        return String::new();
    };
    let mut paragraphs: Vec<String> = doc
        .select(&paragraph_selector)
        .map(jsoup_text)
        .filter(|text| !text.trim().is_empty())
        .collect();
    if paragraphs.is_empty() {
        let Ok(body_selector) = parse_selector("body") else {
            return String::new();
        };
        paragraphs = doc
            .select(&body_selector)
            .map(jsoup_text)
            .filter(|text| !text.trim().is_empty())
            .collect();
    }
    paragraphs.join("\n\n")
}

const DATE_FORMAT: &str = "%Y-%m-%d %H:%M:%S%.6f";

#[must_use]
pub(crate) fn chapter_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    let Ok(naive) = NaiveDateTime::parse_from_str(raw, DATE_FORMAT) else {
        return 0;
    };
    Prague
        .from_local_datetime(&naive)
        .earliest()
        .map_or(0, |datetime| datetime.timestamp_millis())
}

#[must_use]
pub(crate) fn api_url(endpoint: &str) -> String {
    format!("{BASE_URL}/api/{endpoint}")
}

#[must_use]
pub(crate) fn chapter_data_url(manga_id: &str) -> String {
    format!(
        "{BASE_URL}/api/chapterdata?mangaId={}",
        encode_query(manga_id)
    )
}

#[must_use]
pub(crate) fn page_data_url(manga_id: &str, chapter_id: &str) -> String {
    format!(
        "{BASE_URL}/api/pagedata?mangaId={}&chapterId={}",
        encode_query(manga_id),
        encode_query(chapter_id)
    )
}

#[must_use]
pub(crate) fn encode_query(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[must_use]
pub(crate) fn manga_url(manga_url: &str) -> String {
    format!("{BASE_URL}{READER_PATH}?m={manga_url}")
}

#[must_use]
pub(crate) fn chapter_url(chapter: &ext_common::api::SChapter, manga_id: &str) -> String {
    format!("{BASE_URL}{READER_PATH}?m={manga_id}&c={}", chapter.url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_encode_non_ascii_and_reserved_characters() {
        assert_eq!(encode_query("198"), "198");
        assert_eq!(encode_query("/zzzz-missing"), "%2Fzzzz-missing");
        assert_eq!(
            chapter_data_url("/zzzz-missing"),
            "https://manga-boomers.cz/api/chapterdata?mangaId=%2Fzzzz-missing"
        );
        assert_eq!(
            page_data_url("198", "14952"),
            "https://manga-boomers.cz/api/pagedata?mangaId=198&chapterId=14952"
        );
    }

    #[test]
    fn dates_are_prague_wall_clock_times() {
        assert_eq!(
            chapter_date(Some("2023-06-07 05:58:14.000000")),
            1_686_110_294_000
        );
        assert_eq!(
            chapter_date(Some("2023-01-07 05:58:14.000000")),
            1_673_067_494_000
        );
        assert_eq!(chapter_date(Some("nonsense")), 0);
        assert_eq!(chapter_date(None), 0);
    }

    #[test]
    fn descriptions_join_paragraphs() {
        assert_eq!(
            description_from_html("<p> One </p>\n<p>Two</p>"),
            "One\n\nTwo"
        );
        assert_eq!(description_from_html("plain"), "plain");
    }

    #[test]
    fn statuses_follow_the_translation_state() {
        assert_eq!(status_code(Some("Dokončeno")), 2);
        assert_eq!(status_code(Some(" Překládá se ")), 1);
        assert_eq!(status_code(Some("Pozastaveno")), 6);
        assert_eq!(status_code(None), 0);
    }
}
