use ext_common::api::{
    ContentRating, ExtraInfo, MangaStats, MangasPage, Page, SChapter, SManga, STATUS_COMPLETED,
    STATUS_ONGOING, STATUS_UNKNOWN, SourceError, UpdateStrategy,
};
use ext_common::markdown::escape_markdown;
use scraper::{ElementRef, Html};
use serde::Deserialize;
use serde_json::Map;
use url::Url;

use crate::html::{abs_url, jsoup_text, own_text, parse_selector, select_first};

#[derive(Clone, Default)]
pub(crate) struct FilterData {
    pub(crate) genres: Vec<(String, String)>,
    pub(crate) authors: Vec<(String, String)>,
    pub(crate) translators: Vec<(String, String)>,
}

#[derive(Deserialize)]
pub(crate) struct PagesResponse {
    pub(crate) items: Vec<PageDto>,
    #[serde(rename = "total_pages_count")]
    pub(crate) total: i32,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    image: String,
    #[serde(rename = "page_number")]
    number: i32,
}

impl PageDto {
    pub(crate) fn into_page(self) -> Page {
        Page {
            index: self.number,
            url: String::new(),
            image_url: Some(self.image),
            music_key: None,
        }
    }
}

pub(crate) fn get_slug(base: &Url, segment: &str) -> Result<String, SourceError> {
    let resolved = base
        .join(segment)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    resolved
        .path_segments()
        .and_then(|mut iter| iter.nth(1))
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other(format!("missing slug in {segment}")))
}

pub(crate) fn parse_catalog(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_selector = parse_selector(".manga-grid a")?;
    let title_selector = parse_selector("h3")?;
    let img_selector = parse_selector("img")?;
    let mut mangas = Vec::new();
    for element in document.select(&card_selector) {
        let href = element.attr("href").unwrap_or_default();
        let title = element
            .select(&title_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))
            .map(jsoup_text)?;
        let thumbnail_url = element
            .select(&img_selector)
            .next()
            .map(|img| abs_url(base, img, "src"))
            .filter(|url| !url.is_empty());
        mangas.push(SManga {
            url: get_slug(base, href)?,
            title: Some(title),
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        });
    }
    let link_selector = parse_selector(".pagination .step-links a")?;
    let has_next_page = document
        .select(&link_selector)
        .next_back()
        .is_some_and(|link| jsoup_text(link).contains(">>"));
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_details(
    manga_url: &str,
    document: &Html,
    base: &Url,
) -> Result<SManga, SourceError> {
    let title = select_first(document, ".manga-info .manga-title")?
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))
        .map(jsoup_text)?;
    let thumbnail_url = select_first(document, ".preview-image img")?
        .map(|img| abs_url(base, img, "src"))
        .filter(|url| !url.is_empty());
    let description = select_first(document, ".manga-info .description-section p")?
        .map(|el| escape_markdown(&jsoup_text(el)))
        .filter(|text| !text.is_empty());
    let mut genres = find_paragraph_links(document, "Жанри")?;
    genres.sort_by_key(|item| item.to_lowercase());
    let views =
        find_paragraph_span(document, "Переглядів")?.and_then(|text| text.parse::<i64>().ok());
    let author =
        select_first(document, ".manga-info .preview-links[itemprop=author] a")?.map(jsoup_text);
    let status = match find_paragraph_span(document, "Статус")?.as_deref() {
        Some("В процесі") => STATUS_ONGOING,
        Some("Завершено") => STATUS_COMPLETED,
        _ => STATUS_UNKNOWN,
    };
    let score = select_first(document, ".manga-info .score-count")?
        .map_or_else(|| "0".to_owned(), jsoup_text);
    let likes = select_first(document, ".manga-info .likes-count")?
        .map_or_else(|| "0".to_owned(), jsoup_text);
    let dislikes = select_first(document, ".manga-info .dislikes-count")?
        .map_or_else(|| "0".to_owned(), jsoup_text);
    let rating_value = format!("{score} ({likes}|{dislikes})");
    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(title),
        thumbnail_url,
        description,
        genres,
        stats: MangaStats {
            views,
            ..Default::default()
        },
        author,
        status,
        content_rating: Some(ContentRating::Mature),
        extra_info: vec![ExtraInfo {
            label: "Рейтинг".to_owned(),
            value: rating_value,
        }],
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn parse_chapters(
    manga_url: &str,
    document: &Html,
    base: &Url,
) -> Result<Vec<SChapter>, SourceError> {
    let translator = find_translator(document)?;
    let scanlators: Vec<String> = translator.into_iter().collect();
    let link_selector = parse_selector(".manga-chapters .chapters-list a")?;
    let name_selector = parse_selector(".chapter-name")?;
    let mut chapters = Vec::new();
    for element in document.select(&link_selector) {
        let href = element.attr("href").unwrap_or_default();
        let mut name = own_text(element);
        if let Some(sub) = element.select(&name_selector).next().map(jsoup_text)
            && !sub.is_empty()
        {
            if !name.is_empty() {
                name.push(' ');
            }
            name.push_str(&sub);
        }
        chapters.push(SChapter {
            url: get_slug(base, href)?,
            name,
            chapter_number: -1.0,
            number: Some("nan".to_owned()),
            scanlators: scanlators.clone(),
            memo: Map::new(),
            ..Default::default()
        });
    }
    if chapters.is_empty() {
        chapters.push(SChapter {
            url: manga_url.to_owned(),
            name: "1 розділ".to_owned(),
            chapter_number: -1.0,
            number: Some("nan".to_owned()),
            scanlators,
            memo: Map::new(),
            ..Default::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

pub(crate) fn parse_filter_data(document: &Html) -> Result<FilterData, SourceError> {
    let genre_selector = parse_selector(".catalog-filter-genre-name")?;
    let author_selector = parse_selector(".catalog-filter-select#author option")?;
    let translator_selector = parse_selector(".catalog-filter-select#translate_author option")?;
    let genres = document
        .select(&genre_selector)
        .map(|el| {
            let text = jsoup_text(el);
            let encoded = text.replace(' ', "+");
            (text, encoded)
        })
        .collect();
    let authors = document
        .select(&author_selector)
        .map(|el| {
            let value = el.attr("value").unwrap_or_default().replace(' ', "+");
            (jsoup_text(el), value)
        })
        .collect();
    let translators = document
        .select(&translator_selector)
        .map(|el| {
            let value = el.attr("value").unwrap_or_default().replace(' ', "+");
            (jsoup_text(el), value)
        })
        .collect();
    Ok(FilterData {
        genres,
        authors,
        translators,
    })
}

fn find_paragraph<'a>(
    document: &'a Html,
    needle: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    let selector = parse_selector(".manga-info p")?;
    Ok(document
        .select(&selector)
        .find(|p| jsoup_text(*p).contains(needle)))
}

fn find_paragraph_links(document: &Html, needle: &str) -> Result<Vec<String>, SourceError> {
    let Some(paragraph) = find_paragraph(document, needle)? else {
        return Ok(Vec::new());
    };
    let link_selector = parse_selector("a")?;
    Ok(paragraph.select(&link_selector).map(jsoup_text).collect())
}

fn find_paragraph_span(document: &Html, needle: &str) -> Result<Option<String>, SourceError> {
    let Some(paragraph) = find_paragraph(document, needle)? else {
        return Ok(None);
    };
    let span_selector = parse_selector("span")?;
    Ok(paragraph.select(&span_selector).next().map(jsoup_text))
}

fn find_translator(document: &Html) -> Result<Option<String>, SourceError> {
    let Some(paragraph) = find_paragraph(document, "Переклад")? else {
        return Ok(None);
    };
    let selector = parse_selector(".preview-links[itemprop=translator] a")?;
    Ok(paragraph.select(&selector).next().map(jsoup_text))
}
