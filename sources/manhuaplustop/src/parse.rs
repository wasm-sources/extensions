use std::sync::LazyLock;

use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::Map;
use url::Url;

use crate::date::parse_relative_date;
use crate::html::{abs_url, elements_text, image_url, jsoup_text, parse_selector, strip_domain};
use crate::markdown::Description;

const MANGA_SELECTOR: &str = "div.items div.item";
const LINK_SELECTOR: &str = "h3 a";
const THUMBNAIL_SELECTOR: &str = "div.image img";
const NEXT_PAGE_SELECTOR: &str = "ul.pagination li.active + li";

static ALT_TITLE_SEPARATOR_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\s*;\s*|\s+/\s+").ok());

pub(crate) fn parse_manga_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let manga_selector = parse_selector(MANGA_SELECTOR)?;
    let link_selector = parse_selector(LINK_SELECTOR)?;
    let thumbnail_selector = parse_selector(THUMBNAIL_SELECTOR)?;
    let mut mangas = Vec::new();
    for element in doc.select(&manga_selector) {
        let link = element
            .select(&link_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
        let thumbnail_url = element
            .select(&thumbnail_selector)
            .next()
            .and_then(|image| image_url(base, image));
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(link)),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        });
    }
    let next_selector = parse_selector(NEXT_PAGE_SELECTOR)?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_selector).next().is_some(),
    })
}

pub(crate) fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let info_selector = parse_selector("article#item-detail")?;
    let info = doc
        .select(&info_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga details".to_owned()))?;
    let title_selector = parse_selector("h1.title-detail")?;
    let title = info
        .select(&title_selector)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let author = joined(info, "li.author p.col-xs-8 a")?;
    let genre = joined(info, "li.kind p.col-xs-8 a")?;
    let status = status(info)?;
    let thumbnail_selector = parse_selector("div.col-image img")?;
    let thumbnail_url = info
        .select(&thumbnail_selector)
        .next()
        .and_then(|image| image_url(base, image));
    let other_selector = parse_selector("h2.other-name")?;
    let alt_titles: Vec<String> = info
        .select(&other_selector)
        .next()
        .map_or_default(|other| split_alt_titles(&jsoup_text(other)))
        .into_iter()
        .filter(|name| *name != title)
        .collect();
    Ok(SManga {
        url: String::new(),
        title: Some(title),
        artist: None,
        author,
        description: description(info, base)?,
        genre,
        status,
        thumbnail_url,
        alt_titles,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn chapter_selector() -> Result<Selector, SourceError> {
    parse_selector("div.list-chapter li.row:not(.heading)")
}

pub(crate) fn parse_chapter(
    element: ElementRef<'_>,
    base: &Url,
    now_ms: i64,
) -> Result<SChapter, SourceError> {
    let link_selector = parse_selector("a")?;
    let link = element
        .select(&link_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
    let date_selector = parse_selector("div.col-xs-4")?;
    let date = elements_text(element.select(&date_selector));
    Ok(SChapter {
        url: strip_domain(&abs_url(base, link, "href")),
        name: jsoup_text(link),
        chapter_number: -1.0,
        scanlator: None,
        date_upload: parse_relative_date(&date, now_ms),
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn parse_page_list(html: &str, base: &Url) -> Result<Vec<Page>, SourceError> {
    let fragment = Html::parse_fragment(html);
    let selector = parse_selector("div.page-chapter > img")?;
    Ok(fragment
        .select(&selector)
        .filter_map(|image| image_url(base, image))
        .enumerate()
        .map(|(index, url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(url),
            music_key: None,
        })
        .collect())
}

fn joined(info: ElementRef<'_>, css: &str) -> Result<Option<String>, SourceError> {
    let selector = parse_selector(css)?;
    let values: Vec<String> = info.select(&selector).map(jsoup_text).collect();
    let joined = values.join(", ");
    Ok(if joined.is_empty() {
        None
    } else {
        Some(joined)
    })
}

fn status(info: ElementRef<'_>) -> Result<i32, SourceError> {
    let selector = parse_selector("li.status p.col-xs-8")?;
    let Some(status) = info.select(&selector).next().map(jsoup_text) else {
        return Ok(0);
    };
    Ok(match status.to_lowercase().as_str() {
        "ongoing" => 1,
        "completed" => 2,
        "on-hold" => 6,
        "canceled" => 5,
        _ => 0,
    })
}

fn description(info: ElementRef<'_>, base: &Url) -> Result<Option<String>, SourceError> {
    let paragraph_selector = parse_selector("div.detail-content p")?;
    let title_selector = parse_selector("h1.title-detail")?;
    let other_selector = parse_selector("h2.other-name")?;
    let title = info
        .select(&title_selector)
        .next()
        .map_or_default(jsoup_text);
    let names = info
        .select(&other_selector)
        .next()
        .map_or_default(|other| split_alt_titles(&jsoup_text(other)));
    let mut description = Description::default();
    description.description_html(info.select(&paragraph_selector).next(), base, true);
    let titles: Vec<String> = names.into_iter().filter(|name| *name != title).collect();
    description.alt_titles(&titles, "Alternative Names");
    Ok(description.build())
}

fn split_alt_titles(text: &str) -> Vec<String> {
    let Some(regex) = ALT_TITLE_SEPARATOR_RE.as_ref() else {
        return vec![text.to_owned()];
    };
    regex.split(text).map(str::to_owned).collect()
}

#[derive(Deserialize)]
pub(crate) struct ImageList {
    pub html: String,
}
