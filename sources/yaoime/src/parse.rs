use std::collections::HashMap;

use ext_common::api::{MangasPage, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use url::Url;

use crate::BASE_URL;
use crate::dto::SeriesLdDto;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;
const COMIC_SERIES: &str = "ComicSeries";

fn sel(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn failure(error: impl std::fmt::Display) -> SourceError {
    SourceError::Other(error.to_string())
}

fn text_of(el: ElementRef<'_>) -> String {
    el.text().collect::<String>()
}

fn own_text(el: ElementRef<'_>) -> String {
    el.children()
        .filter_map(|node| node.value().as_text().map(|text| text.to_string()))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn absolute(raw: &str) -> Option<String> {
    Url::parse(BASE_URL).ok()?.join(raw).ok().map(String::from)
}

fn abs_attr(el: ElementRef<'_>, attr: &str) -> Option<String> {
    el.value().attr(attr).and_then(absolute)
}

fn without_query(raw: &str) -> String {
    match Url::parse(raw) {
        Ok(mut url) => {
            url.set_query(None);
            url.to_string()
        }
        Err(_) => raw.to_owned(),
    }
}

pub(crate) fn series_id(raw: &str) -> Result<String, SourceError> {
    let url = Url::parse(raw).map_err(failure)?;
    url.path_segments()
        .and_then(|mut segments| segments.nth(1).map(str::to_owned))
        .ok_or_else(|| SourceError::Other(format!("no series id in {raw}")))
}

fn cover_url(img: ElementRef<'_>) -> Option<String> {
    abs_attr(img, "src").map(|url| without_query(&url))
}

pub(crate) fn browse_page(doc: &Html) -> Result<MangasPage, SourceError> {
    let root = doc.root_element();
    let tile_sel = sel("a.tile")?;
    let img_sel = sel("img")?;
    let covers: HashMap<String, Option<String>> = root
        .select(&tile_sel)
        .map(|tile| {
            let href = tile.value().attr("href").unwrap_or_default().to_owned();
            let cover = tile.select(&img_sel).next().and_then(cover_url);
            (href, cover)
        })
        .collect();
    let card_sel = sel("a.card-title")?;
    let mut mangas = Vec::new();
    for link in root.select(&card_sel) {
        let href = link.value().attr("href").unwrap_or_default();
        let url = series_id(&absolute(href).unwrap_or_default())?;
        mangas.push(SManga {
            url,
            title: Some(link.value().attr("title").unwrap_or_default().to_owned()),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: STATUS_UNKNOWN,
            thumbnail_url: covers.get(href).cloned().flatten(),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        });
    }
    let nav_sel = sel("nav a")?;
    let has_next_page = root
        .select(&nav_sel)
        .any(|link| own_text(link).contains("Next"));
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn section_with_heading<'a>(
    root: ElementRef<'a>,
    heading: &str,
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let section_sel = sel("section")?;
    Ok(root
        .select(&section_sel)
        .filter(|section| {
            section
                .children()
                .filter_map(ElementRef::wrap)
                .any(|child| child.value().name() == "h2" && own_text(child).contains(heading))
        })
        .collect())
}

fn credits(root: ElementRef<'_>) -> Result<Option<ElementRef<'_>>, SourceError> {
    let div_sel = sel("h1 ~ div")?;
    let author_sel = sel(r#"a[href^="/author/"]"#)?;
    Ok(root.select(&div_sel).find(|div| {
        div.children()
            .filter_map(ElementRef::wrap)
            .any(|child| author_sel.matches(&child))
    }))
}

fn credit_names(credits: ElementRef<'_>) -> (Vec<String>, Vec<String>) {
    let mut authors = Vec::new();
    let mut artists = Vec::new();
    let mut role = String::new();
    for node in credits.children() {
        if let Some(text) = node.value().as_text() {
            if !text.trim().is_empty() {
                role = text.to_lowercase();
            }
        } else if let Some(el) = ElementRef::wrap(node)
            && el.value().name() == "a"
        {
            if role.contains("story") {
                authors.push(text_of(el));
            }
            if role.contains("art") {
                artists.push(text_of(el));
            }
        }
    }
    (authors, artists)
}

fn joined(values: &[String]) -> Option<String> {
    let joined = values.join(", ");
    (!joined.is_empty()).then_some(joined)
}

fn status_code(root: ElementRef<'_>) -> Result<i32, SourceError> {
    let dt_sel = sel("dt")?;
    let status = root
        .select(&dt_sel)
        .find(|dt| own_text(*dt).contains("Status"))
        .and_then(|dt| dt.next_siblings().find_map(ElementRef::wrap))
        .map(|dd| text_of(dd).to_lowercase());
    Ok(match status.as_deref().map(str::trim) {
        Some("completed") => STATUS_COMPLETED,
        Some("releasing") => STATUS_ONGOING,
        Some("hiatus") => STATUS_ON_HIATUS,
        Some("cancelled") => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    })
}

fn links_block(root: ElementRef<'_>) -> Result<Vec<ext_common::api::ExternalLink>, SourceError> {
    let link_sel = sel("a[href]")?;
    let mut lines = Vec::new();
    for section in section_with_heading(root, "Read or buy")? {
        for link in section.select(&link_sel) {
            let href = abs_attr(link, "href").unwrap_or_default();
            lines.push(ext_common::api::ExternalLink {
                label: text_of(link),
                url: href,
                language: None,
            });
        }
    }
    Ok(lines)
}

fn synopsis(root: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let prose_sel = sel(".prose-text")?;
    for section in section_with_heading(root, "Synopsis")? {
        if let Some(prose) = section.select(&prose_sel).next() {
            return Ok(Some(text_of(prose).trim().to_owned()));
        }
    }
    Ok(None)
}

fn description(
    synopsis: Option<String>,
    alt_titles: &[String],
    links: &[ext_common::api::ExternalLink],
) -> Option<String> {
    let mut text = synopsis.unwrap_or_default();
    if !alt_titles.is_empty() {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str("Alternative titles:\n");
        let items: Vec<String> = alt_titles
            .iter()
            .map(|title| format!("- {title}"))
            .collect();
        text.push_str(&items.join("\n"));
    }
    if !links.is_empty() {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str("Links:\n");
        let items: Vec<String> = links
            .iter()
            .map(|link| format!("- [{}]({})", link.label, link.url))
            .collect();
        text.push_str(&items.join("\n"));
    }
    (!text.is_empty()).then_some(text)
}

pub(crate) fn series_ld(doc: &Html) -> Result<SeriesLdDto, SourceError> {
    let script_sel = sel(r#"script[type="application/ld+json"]"#)?;
    let mut entries = Vec::new();
    for script in doc.root_element().select(&script_sel) {
        let parsed: Vec<SeriesLdDto> = serde_json::from_str(&text_of(script)).map_err(failure)?;
        entries.extend(parsed);
    }
    entries
        .into_iter()
        .find(|entry| entry.kind == COMIC_SERIES)
        .ok_or_else(|| SourceError::Other("no ComicSeries metadata".to_owned()))
}

pub(crate) fn details(doc: &Html, series: &SeriesLdDto) -> Result<SManga, SourceError> {
    let root = doc.root_element();
    let url = series_id(&series.url.clone().unwrap_or_default())?;
    let title = series
        .name
        .clone()
        .ok_or_else(|| SourceError::Other("missing series name".to_owned()))?;
    let (authors, artists) = match credits(root)? {
        Some(credits) => credit_names(credits),
        None => (Vec::new(), Vec::new()),
    };
    let genre_sel = sel("a[href^=\"/genre/\"], a[href^=\"/tag/\"]")?;
    let genres: Vec<String> = root.select(&genre_sel).map(text_of).collect();
    let links = links_block(root)?;
    let synopsis = synopsis(root)?;
    Ok(SManga {
        url,
        title: Some(title),
        artist: joined(&artists),
        author: joined(&authors),
        description: description(synopsis, &series.alternate_name, &links),
        alt_titles: series.alternate_name.clone(),
        trackers: ext_common::metadata::parse_trackers(links.iter().map(|l| l.url.as_str())),
        external_links: links,
        genre: joined(&genres),
        status: status_code(root)?,
        thumbnail_url: series.image.as_deref().map(without_query),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}
