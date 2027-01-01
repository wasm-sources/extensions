use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError};
use scraper::node::Node;
use scraper::{ElementRef, Html};
use serde::Deserialize;
use url::Url;

use crate::html::{abs_attr, css, normalize, path_and_query, text};

const SERIES_SELECTOR: &str = ".series-card a.series-card-link";
const SEARCH_SELECTOR: &str = ".search-series-results .series-card a.series-card-link";
const CHAPTER_SELECTOR: &str = "article.chapter-item a.chapter-link";

#[derive(Deserialize)]
struct AjaxConfig {
    nonce: String,
}

#[derive(Deserialize)]
pub(crate) struct LoadMoreData {
    pub html: String,
    pub has_more: bool,
}

#[derive(Deserialize)]
pub(crate) struct LoadMore {
    pub data: LoadMoreData,
}

pub(crate) struct MoreSeed {
    pub nonce: String,
    pub category: String,
}

pub(crate) struct SeriesPage {
    pub manga: SManga,
    pub chapters: Vec<SChapter>,
    pub more: Option<MoreSeed>,
}

pub(crate) fn missing() -> SourceError {
    SourceError::Other("element not found".into())
}

pub(crate) fn grid_page(raw: &str, base: &Url) -> Result<(String, MangasPage), SourceError> {
    let document = Html::parse_document(raw);
    let nonce = nonce(&document)?;
    let page = MangasPage {
        mangas: series(&document, base, SERIES_SELECTOR)?,
        has_next_page: has(&document, "#load-more-series-grid")?,
    };
    Ok((nonce, page))
}

pub(crate) fn grid_fragment(more: &LoadMoreData, base: &Url) -> Result<MangasPage, SourceError> {
    let fragment = Html::parse_fragment(&more.html);
    Ok(MangasPage {
        mangas: series(&fragment, base, SERIES_SELECTOR)?,
        has_next_page: more.has_more,
    })
}

pub(crate) fn search_page(raw: &str, base: &Url) -> Result<MangasPage, SourceError> {
    let document = Html::parse_document(raw);
    Ok(MangasPage {
        mangas: series(&document, base, SEARCH_SELECTOR)?,
        has_next_page: false,
    })
}

pub(crate) fn series_page(
    raw: &str,
    base: &Url,
    url: &str,
    fetch_chapters: bool,
) -> Result<SeriesPage, SourceError> {
    let document = Html::parse_document(raw);
    let manga = details(&document, base, url)?;
    if !fetch_chapters {
        return Ok(SeriesPage {
            manga,
            chapters: Vec::new(),
            more: None,
        });
    }
    let chapters = chapters(&document, base)?;
    let more = match document.select(&css("#load-more-series")?).next() {
        Some(button) => Some(MoreSeed {
            nonce: nonce(&document)?,
            category: button
                .value()
                .attr("data-category")
                .unwrap_or_default()
                .to_owned(),
        }),
        None => None,
    };
    Ok(SeriesPage {
        manga,
        chapters,
        more,
    })
}

pub(crate) fn chapter_fragment(html: &str, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    chapters(&Html::parse_fragment(html), base)
}

pub(crate) fn pages(raw: &str, base: &Url) -> Result<Vec<Page>, SourceError> {
    let document = Html::parse_document(raw);
    Ok(document
        .select(&css(".entry-content figure > img")?)
        .zip(0..)
        .map(|(img, index)| Page {
            index,
            url: String::new(),
            image_url: Some(abs_attr(base, img, "data-src")),
            music_key: None,
        })
        .collect())
}

fn has(document: &Html, selector: &str) -> Result<bool, SourceError> {
    Ok(document.select(&css(selector)?).next().is_some())
}

fn nonce(document: &Html) -> Result<String, SourceError> {
    let script = document
        .select(&css("script#mangaverse-load-more-js-extra")?)
        .next()
        .ok_or_else(missing)?;
    let raw: String = script.text().collect();
    let json = raw
        .split_once('=')
        .and_then(|(_, rest)| rest.rsplit_once(';'))
        .map(|(json, _)| json.trim())
        .ok_or_else(missing)?;
    let config: AjaxConfig =
        serde_json::from_str(json).map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(config.nonce)
}

fn series(document: &Html, base: &Url, selector: &str) -> Result<Vec<SManga>, SourceError> {
    document
        .select(&css(selector)?)
        .map(|link| series_card(base, link))
        .collect()
}

fn series_card(base: &Url, link: ElementRef<'_>) -> Result<SManga, SourceError> {
    let title = child(link, ".series-card-title")?;
    let thumbnail_url = link
        .select(&css(".series-card-thumb")?)
        .next()
        .and_then(|thumb| thumb.value().attr("style"))
        .and_then(cover_url)
        .map(|cover| original_size(&cover));
    Ok(SManga {
        url: path_and_query(&abs_attr(base, link, "href")),
        title: Some(text(title)),
        thumbnail_url,
        ..SManga::default()
    })
}

fn chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    document
        .select(&css(CHAPTER_SELECTOR)?)
        .map(|link| chapter(base, link))
        .collect()
}

fn chapter(base: &Url, link: ElementRef<'_>) -> Result<SChapter, SourceError> {
    let name = text(child(link, ".chapter-title")?);
    Ok(SChapter {
        url: path_and_query(&abs_attr(base, link, "href")),
        chapter_number: chapter_number(&name),
        name,
        ..SChapter::default()
    })
}

fn details(document: &Html, base: &Url, url: &str) -> Result<SManga, SourceError> {
    let title = document
        .select(&css("h1.series-title")?)
        .next()
        .ok_or_else(missing)?;
    let description = document
        .select(&css(".series-description")?)
        .next()
        .and_then(description);
    let thumbnail_url = document
        .select(&css(".series-header-thumbnail img")?)
        .next()
        .map(|img| original_size(&abs_attr(base, img, "src")));
    Ok(SManga {
        url: url.to_owned(),
        title: Some(text(title)),
        description,
        thumbnail_url,
        initialized: true,
        ..SManga::default()
    })
}

fn child<'a>(element: ElementRef<'a>, selector: &str) -> Result<ElementRef<'a>, SourceError> {
    element.select(&css(selector)?).next().ok_or_else(missing)
}

fn description(block: ElementRef<'_>) -> Option<String> {
    let paragraphs = block
        .select(&css("p").ok()?)
        .map(|paragraph| normalize(&inline_markdown(paragraph)))
        .filter(|paragraph| !paragraph.is_empty())
        .collect::<Vec<_>>();
    let joined = if paragraphs.is_empty() {
        normalize(&inline_markdown(block))
    } else {
        paragraphs.join("\n\n")
    };
    (!joined.is_empty()).then_some(joined)
}

fn inline_markdown(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    for node in element.children() {
        match node.value() {
            Node::Text(raw) => out.push_str(raw),
            Node::Element(_) => {
                let Some(child) = ElementRef::wrap(node) else {
                    continue;
                };
                let inner = inline_markdown(child);
                match child.value().name() {
                    "em" | "i" => wrap(&mut out, "*", &inner),
                    "strong" | "b" => wrap(&mut out, "**", &inner),
                    "br" => out.push('\n'),
                    _ => out.push_str(&inner),
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    out
}

fn wrap(out: &mut String, marker: &str, inner: &str) {
    out.push_str(marker);
    out.push_str(inner);
    out.push_str(marker);
}

fn cover_url(style: &str) -> Option<String> {
    let (_, rest) = style.split_once("url('")?;
    let (cover, _) = rest.split_once("')")?;
    (!cover.is_empty()).then(|| cover.to_owned())
}

fn original_size(url: &str) -> String {
    let Some(dot) = url.rfind('.') else {
        return url.to_owned();
    };
    let extension = &url[dot + 1..];
    if extension.is_empty() || !extension.chars().all(char::is_alphanumeric) {
        return url.to_owned();
    }
    let stem = &url[..dot];
    let Some(dash) = stem.rfind('-') else {
        return url.to_owned();
    };
    let size = &stem[dash + 1..];
    match size.split_once('x') {
        Some((width, height))
            if !width.is_empty()
                && !height.is_empty()
                && width.chars().all(|c| c.is_ascii_digit())
                && height.chars().all(|c| c.is_ascii_digit()) =>
        {
            format!("{}{}", &stem[..dash], &url[dot..])
        }
        _ => url.to_owned(),
    }
}

fn chapter_number(name: &str) -> f32 {
    let tail = name.rsplit_once(", ").map_or(name, |(_, tail)| tail);
    first_number(tail)
        .and_then(|number| number.parse().ok())
        .unwrap_or(-1.0)
}

fn first_number(text: &str) -> Option<&str> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let rest = &text[start..];
    let whole = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let fraction = rest[whole..]
        .strip_prefix('.')
        .map(|tail| {
            tail.find(|c: char| !c.is_ascii_digit())
                .unwrap_or(tail.len())
        })
        .filter(|digits| *digits > 0)
        .map_or(0, |digits| digits + 1);
    Some(&rest[..whole + fraction])
}
