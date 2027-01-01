use std::collections::HashSet;

use ext_common::api::{Page, SChapter, SManga, SourceError, UpdateStrategy};
use scraper::{Html, Selector};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::flight::Payloads;

#[derive(Deserialize)]
struct CatalogDto {
    obras: Vec<WorkDto>,
}

#[derive(Deserialize)]
pub(crate) struct WorkDto {
    key: String,
    titulo: String,
    imagen: Option<String>,
    contenido: Value,
}

#[derive(Deserialize)]
struct ChapterDto {
    number: f64,
    title: String,
    #[serde(rename = "publishedAt")]
    published_at: Option<String>,
}

#[derive(Deserialize)]
struct ReaderDto {
    #[serde(rename = "chapterId")]
    _chapter_id: String,
    pages: Vec<PageDto>,
}

#[derive(Deserialize)]
struct PageDto {
    #[serde(rename = "imageUrl")]
    image_url: String,
}

fn invalid(message: &str, error: &serde_json::Error) -> SourceError {
    SourceError::Other(format!("{message}: {error}"))
}

pub(crate) fn parse_catalog(payloads: &Payloads) -> Result<Vec<WorkDto>, SourceError> {
    let found = payloads
        .find(&|map| map.contains_key("obras"))
        .ok_or_else(|| SourceError::Other("missing catalog payload".to_owned()))?;
    let catalog: CatalogDto =
        serde_json::from_value(found).map_err(|error| invalid("invalid catalog", &error))?;
    Ok(catalog.obras)
}

pub(crate) fn parse_reader_pages(payloads: &Payloads) -> Result<Vec<Page>, SourceError> {
    let found = payloads
        .find(&|map| map.contains_key("chapterId") && map.contains_key("pages"))
        .ok_or_else(|| SourceError::Other("missing reader payload".to_owned()))?;
    let reader: ReaderDto =
        serde_json::from_value(found).map_err(|error| invalid("invalid reader", &error))?;
    Ok(reader
        .pages
        .iter()
        .enumerate()
        .map(|(index, item)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(item.image_url.clone()),
            music_key: None,
        })
        .collect())
}

impl WorkDto {
    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    pub(crate) fn titulo(&self) -> &str {
        &self.titulo
    }
}

pub(crate) fn work_to_manga(work: &WorkDto) -> SManga {
    SManga {
        url: work.key.clone(),
        title: Some(work.titulo.clone()),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url: work.imagen.clone(),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn parse_details(work: &WorkDto, doc: &Html) -> SManga {
    let mut manga = work_to_manga(work);
    manga.description = meta_content(doc, "meta[name=description]");
    manga.status = match find_key(&work.contenido, "data-publication-status")
        .and_then(content_of)
        .as_deref()
    {
        Some("ongoing") => 1,
        Some("completed") => 2,
        _ => 0,
    };
    manga
}

pub(crate) fn parse_chapters(work: &WorkDto) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for volume in volumes(&work.contenido) {
        let Some(volume_path) = find_key(volume, "href").and_then(content_of) else {
            return Err(SourceError::Other("missing volume href".to_owned()));
        };
        let Some(chapters_value) = find_key(volume, "chapters") else {
            return Err(SourceError::Other("missing volume chapters".to_owned()));
        };
        let list: Vec<ChapterDto> = serde_json::from_value(chapters_value.clone())
            .map_err(|error| invalid("invalid chapters", &error))?;
        chapters.extend(
            list.iter()
                .map(|chapter| chapter_to_schapter(chapter, &volume_path)),
        );
    }
    let mut seen = HashSet::new();
    chapters.retain(|chapter| seen.insert(chapter.url.clone()));
    chapters.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
    Ok(chapters)
}

fn chapter_to_schapter(chapter: &ChapterDto, volume_path: &str) -> SChapter {
    let number_text = short_number(chapter.number);
    let url = format!("{}/{number_text}", volume_path.replace("/tomo/", "/leer/"));
    let name = if chapter.title.starts_with("Capítulo") {
        chapter.title.clone()
    } else {
        format!("Capítulo {number_text}: {}", chapter.title)
    };
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    let chapter_number = chapter.number as f32;
    SChapter {
        url,
        name,
        chapter_number,
        scanlator: None,
        date_upload: chapter
            .published_at
            .as_deref()
            .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
            .map_or(0, |date| date.timestamp_millis()),
        memo: Map::new(),
        ..Default::default()
    }
}

fn short_number(number: f64) -> String {
    if number.fract() == 0.0 {
        format!("{number:.0}")
    } else {
        number.to_string()
    }
}

fn volumes(value: &Value) -> Vec<&Value> {
    match value {
        Value::Object(map) => {
            if map.contains_key("data-book-number") {
                vec![value]
            } else {
                map.values().flat_map(volumes).collect()
            }
        }
        Value::Array(items) => items.iter().flat_map(volumes).collect(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Vec::new(),
    }
}

fn find_key<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(map) => map
            .get(key)
            .or_else(|| map.values().find_map(|item| find_key(item, key))),
        Value::Array(items) => items.iter().find_map(|item| find_key(item, key)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

fn content_of(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

fn meta_content(doc: &Html, css: &str) -> Option<String> {
    let selector = Selector::parse(css).ok()?;
    doc.select(&selector)
        .next()
        .and_then(|meta| meta.attr("content").map(str::to_owned))
}
