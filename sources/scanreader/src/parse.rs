use std::sync::LazyLock;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::NaiveDate;
use chrono::TimeZone;
use chrono_tz::Europe::Paris;
use ext_common::api::{Page, SChapter, SManga, SourceError};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde::Deserialize;
use url::Url;

use crate::html::{
    abs_url, element_sibling_after, element_sibling_before, jsoup_text, own_text, path_from,
    select_all, select_first,
};

const NOVEL_MARK: &str = "(Novel)";

static ON_CLICK_COVER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"addToHistory\(\d+\s*,\s*'[^']*'\s*,\s*'([^']+)'").ok());
static IMAGE_ARRAY: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"(?:const|let|var)\s+\w+\s*=\s*\[((?:\s*"[A-Za-z0-9+/=]+"(?:\s*,\s*)?)+)\s*]"#)
        .ok()
});
static IMAGE_ITEM: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""([A-Za-z0-9+/=]{20,})""#).ok());

#[derive(Deserialize, Default)]
struct AjaxResponse {
    data: Option<String>,
}

pub(crate) fn cards(doc: &Html, base: &Url, css: &str) -> Vec<SManga> {
    select_all(doc.root_element(), css)
        .into_iter()
        .filter_map(|card| card_manga(card, base))
        .filter(|manga| !is_novel(manga))
        .collect()
}

pub(crate) fn latest_cards(doc: &Html, base: &Url) -> Vec<SManga> {
    select_all(doc.root_element(), "div.manga-cover")
        .into_iter()
        .filter_map(|cover| latest_manga(cover, base))
        .filter(|manga| !is_novel(manga))
        .collect()
}

fn is_novel(manga: &SManga) -> bool {
    manga
        .title
        .as_deref()
        .is_some_and(|title| title.contains(NOVEL_MARK))
}

fn card_manga(card: ElementRef<'_>, base: &Url) -> Option<SManga> {
    let link = select_first(card, "a")?;
    let title = select_first(card, "h3")?;
    Some(SManga {
        url: path_from(base, link.value().attr("href").unwrap_or_default()),
        title: Some(jsoup_text(title)),
        thumbnail_url: cover_from_onclick(link.value().attr("onclick"))
            .or_else(|| lazy_src(base, select_first(card, "img"))),
        ..SManga::default()
    })
}

fn latest_manga(cover: ElementRef<'_>, base: &Url) -> Option<SManga> {
    let link = select_first(cover, "a")?;
    let url = abs_url(base, link, "href");
    if url.is_empty() {
        return None;
    }
    let title = element_sibling_after(cover)
        .and_then(|sibling| select_first(sibling, "h3.manga-title-display"))?;
    Some(SManga {
        url: path_from(base, &url),
        title: Some(jsoup_text(title)),
        thumbnail_url: lazy_src(base, select_first(cover, "img")),
        ..SManga::default()
    })
}

fn cover_from_onclick(onclick: Option<&str>) -> Option<String> {
    let onclick = onclick.filter(|text| !text.trim().is_empty())?;
    let regex = ON_CLICK_COVER.as_ref()?;
    regex
        .captures(onclick)
        .and_then(|captures| captures.get(1))
        .map(|cover| cover.as_str().to_owned())
}

fn lazy_src(base: &Url, img: Option<ElementRef<'_>>) -> Option<String> {
    let img = img?;
    let lazy = abs_url(base, img, "data-lazy-src");
    if !lazy.is_empty() {
        return Some(lazy);
    }
    let srcset = img.value().attr("data-lazy-srcset").unwrap_or_default();
    if !srcset.is_empty() {
        let first = srcset.split(',').next()?.trim();
        return Some(first.split(' ').next().unwrap_or_default().to_owned());
    }
    let src = abs_url(base, img, "src");
    (!src.is_empty() && !src.starts_with("data:")).then_some(src)
}

pub(crate) fn apply_details(doc: &Html, base: &Url, manga: &mut SManga) {
    let root = doc.root_element();
    if let Some(title) = select_first(root, "h1.manga-title") {
        manga.title = Some(jsoup_text(title));
    }
    let cover = select_first(root, "meta[property='og:image']")
        .map(|meta| abs_url(base, meta, "content"))
        .filter(|url| !url.is_empty());
    manga.thumbnail_url = cover
        .or_else(|| lazy_src(base, select_first(root, "img.wp-post-image")))
        .or_else(|| manga.thumbnail_url.clone());
    manga.description = select_first(
        root,
        "div.manga-content div[style*=\"background: #333\" i] p",
    )
    .map(jsoup_text);
    for row in select_all(root, "div.manga-info-grid > div") {
        let (Some(label), Some(value)) = (
            select_first(row, "div:first-child"),
            select_first(row, "div:last-child"),
        ) else {
            continue;
        };
        apply_info_row(&jsoup_text(label).to_lowercase(), value, manga);
    }
}

fn apply_info_row(label: &str, value: ElementRef<'_>, manga: &mut SManga) {
    if label.contains("auteur") {
        manga.author = Some(jsoup_text(value));
    } else if label.contains("genres") {
        let genres: Vec<String> = select_all(value, "span")
            .into_iter()
            .map(jsoup_text)
            .collect();
        manga.genre = (!genres.is_empty()).then(|| genres.join(", "));
    } else if label.contains("statut") {
        manga.status = status_code(&jsoup_text(value).to_lowercase());
    }
}

fn status_code(status: &str) -> i32 {
    if status.contains("cours") {
        1
    } else if status.contains("terminé") {
        2
    } else if status.contains("hiatus") {
        6
    } else if status.contains("licencié") {
        3
    } else {
        0
    }
}

pub(crate) fn ajax_params(doc: &Html) -> Option<(String, String)> {
    let container = select_first(doc.root_element(), "#secure-chapters-container")?;
    let manga_id = container.value().attr("data-manga-id").unwrap_or_default();
    let nonce = container.value().attr("data-nonce").unwrap_or_default();
    (!manga_id.trim().is_empty() && !nonce.trim().is_empty())
        .then(|| (manga_id.to_owned(), nonce.to_owned()))
}

pub(crate) fn ajax_html(body: &str) -> String {
    serde_json::from_str::<AjaxResponse>(body)
        .ok()
        .and_then(|response| response.data)
        .unwrap_or_else(|| body.to_owned())
}

pub(crate) fn chapters(html: &str, base: &Url) -> Vec<SChapter> {
    let fragment = Html::parse_fragment(html);
    select_all(fragment.root_element(), "h4")
        .into_iter()
        .filter_map(|heading| chapter(heading, base))
        .collect()
}

fn chapter(heading: ElementRef<'_>, base: &Url) -> Option<SChapter> {
    let href = heading
        .ancestors()
        .filter_map(ElementRef::wrap)
        .find_map(|ancestor| select_first(ancestor, "a[href*='/chapitre/']"))
        .map(|anchor| abs_url(base, anchor, "href"))
        .filter(|href| !href.is_empty())?;
    let scanlator = heading
        .ancestors()
        .filter_map(ElementRef::wrap)
        .find_map(scanlator_of);
    let date = element_sibling_after(heading).map(own_text);
    Some(SChapter {
        url: path_from(base, &href),
        name: jsoup_text(heading),
        date_upload: parse_list_date(date.as_deref()),
        scanlator,
        ..SChapter::default()
    })
}

fn scanlator_of(ancestor: ElementRef<'_>) -> Option<String> {
    if let Some(team) = select_first(ancestor, "a[title*=\"team\" i]") {
        return Some(jsoup_text(team));
    }
    let solo = select_all(ancestor, "div")
        .into_iter()
        .find(|div| own_text(*div).to_lowercase().contains("solo"))?;
    element_sibling_before(solo).map(jsoup_text)
}

pub(crate) fn parse_list_date(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    NaiveDate::parse_from_str(text.trim(), "%d/%m/%Y")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|start| Paris.from_local_datetime(&start).earliest())
        .map_or(0, |instant| instant.timestamp_millis())
}

pub(crate) fn pages(body: &str) -> Result<Vec<Page>, SourceError> {
    let Some(array) = IMAGE_ARRAY.as_ref().and_then(|regex| regex.captures(body)) else {
        return Ok(Vec::new());
    };
    let Some(items) = array.get(1).map(|group| group.as_str()) else {
        return Ok(Vec::new());
    };
    let Some(item_regex) = IMAGE_ITEM.as_ref() else {
        return Ok(Vec::new());
    };
    item_regex
        .captures_iter(items)
        .filter_map(|captures| captures.get(1))
        .enumerate()
        .map(|(index, encoded)| {
            let bytes = STANDARD
                .decode(encoded.as_str())
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let reversed: String = String::from_utf8_lossy(&bytes).chars().rev().collect();
            Ok(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(reversed),
                music_key: None,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_dates_are_midnight_in_paris() {
        assert_eq!(parse_list_date(Some("24/10/2026")), 1_792_792_800_000);
        assert_eq!(parse_list_date(Some("not a date")), 0);
        assert_eq!(parse_list_date(None), 0);
    }

    #[test]
    fn page_urls_are_reversed_base64_items() {
        let encoded = STANDARD.encode("https://x.test/aaaaaaaaaaaaaaaaaaaa/1.webp");
        let body = format!("<script>const images = [\"{encoded}\"];</script>");
        let pages = pages(&body).unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("pbew.1/aaaaaaaaaaaaaaaaaaaa/tset.x//:sptth")
        );
    }
}
