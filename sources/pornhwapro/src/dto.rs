use std::collections::HashSet;
use std::sync::LazyLock;

use chrono::DateTime;
use ext_common::api::{
    ContentRating, MangaStats, SChapter, SManga, STATUS_CANCELLED, STATUS_COMPLETED,
    STATUS_ON_HIATUS, STATUS_ONGOING, STATUS_UNKNOWN, STATUS_UPCOMING, SourceError, UpdateStrategy,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{chapter_number_string, comic_type_language};
use regex::Regex;
use scraper::Html;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

const NEWEST_CHAPTERS: &str = "chapters";

static INDENTATION: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n? {2,}").ok());
static TITLE_SEPARATOR: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r" *; *| [|/•] ").ok());

#[derive(Deserialize)]
pub(crate) struct QwikDataDto {
    #[serde(rename = "_entry")]
    entry: String,
    #[serde(rename = "_objs")]
    objects: Vec<Value>,
}

impl QwikDataDto {
    pub(crate) fn loader_results(&self) -> Result<Vec<Value>, SourceError> {
        let root = self.resolve(&self.entry)?;
        let loaders = root
            .get("loaders")
            .and_then(Value::as_object)
            .ok_or_else(|| SourceError::Other("missing loaders in q-data".to_owned()))?;
        Ok(loaders.values().cloned().collect())
    }

    fn resolve(&self, index: &str) -> Result<Value, SourceError> {
        let idx = usize::from_str_radix(index, 36)
            .map_err(|error| SourceError::Other(format!("invalid qwik index {index}: {error}")))?;
        let value = self
            .objects
            .get(idx)
            .ok_or_else(|| SourceError::Other(format!("qwik index {idx} out of bounds")))?;
        match value {
            Value::Object(map) => {
                let mut resolved = Map::with_capacity(map.len());
                for (key, item) in map {
                    let item_index = item.as_str().ok_or_else(|| {
                        SourceError::Other(format!("non-string qwik object index for {key}"))
                    })?;
                    resolved.insert(key.clone(), self.resolve(item_index)?);
                }
                Ok(Value::Object(resolved))
            }
            Value::Array(items) => {
                let mut resolved = Vec::with_capacity(items.len());
                for item in items {
                    let item_index = item.as_str().ok_or_else(|| {
                        SourceError::Other("non-string qwik array index".to_owned())
                    })?;
                    resolved.push(self.resolve(item_index)?);
                }
                Ok(Value::Array(resolved))
            }
            Value::String(text) => {
                if text == "\u{0001}" {
                    Ok(Value::Null)
                } else {
                    Ok(Value::String(
                        text.strip_prefix('\u{0006}').unwrap_or(text).to_owned(),
                    ))
                }
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => Ok(value.clone()),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesPageDto {
    pub(crate) items: Vec<SeriesDto>,
    pub(crate) total_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct SeriesDto {
    pub(crate) slug: String,
    #[serde(rename = "type")]
    pub(crate) kind: String,
    title: String,
    status: String,
    #[serde(default)]
    alter: Option<String>,
    #[serde(default)]
    synopsis: Option<String>,
    #[serde(default)]
    poster: Option<String>,
    #[serde(default)]
    counter: Option<i64>,
    #[serde(rename = "is_adult", default)]
    is_adult: bool,
    #[serde(rename = "taxonomy_relation", default)]
    taxonomies: Vec<TaxonomyRelationDto>,
    #[serde(default)]
    chapters: Vec<ChapterDto>,
}

impl SeriesDto {
    pub(crate) fn to_smanga(&self, url: String, image_proxy: &str, initialized: bool) -> SManga {
        let artists = self.names("artist");
        let authors = self.names("author");
        let mut genres = Vec::new();
        genres.push(self.kind.clone());
        for genre in self.names("genre") {
            if !genres.contains(&genre) {
                genres.push(genre);
            }
        }
        let cleaned_synopsis = self.synopsis.as_deref().and_then(|raw| {
            let unescaped = unescape_entities(raw);
            let replaced = INDENTATION.as_ref().map_or_else(
                || unescaped.clone(),
                |re| re.replace_all(&unescaped, " ").into_owned(),
            );
            replaced
                .chars()
                .any(char::is_alphanumeric)
                .then_some(replaced)
        });
        let mut desc = MarkdownDescription::default();
        if let Some(text) = cleaned_synopsis.as_deref() {
            desc.description_text(text);
        }
        let description = desc.build();
        let thumbnail_url = self
            .poster
            .as_deref()
            .filter(|poster| poster.starts_with("http"))
            .map(|poster| {
                let without_query = poster.split('?').next().unwrap_or(poster);
                proxied(without_query, image_proxy)
            });
        SManga {
            url,
            title: Some(unescape_entities(&self.title)),
            alt_titles: self.alt_titles(),
            thumbnail_url,
            artist: (!artists.is_empty()).then(|| artists.join(", ")),
            author: (!authors.is_empty()).then(|| authors.join(", ")),
            status: match self.status.to_lowercase().as_str() {
                "on-going" | "ongoing" => STATUS_ONGOING,
                "end" | "completed" => STATUS_COMPLETED,
                "hiatus" | "on-hold" => STATUS_ON_HIATUS,
                "canceled" => STATUS_CANCELLED,
                "upcoming" => STATUS_UPCOMING,
                _ => STATUS_UNKNOWN,
            },
            original_language: comic_type_language(&self.kind).map(str::to_owned),
            content_rating: self.is_adult.then_some(ContentRating::Adults),
            description,
            genre: None,
            genres,
            stats: MangaStats {
                views: self.counter,
                ..MangaStats::default()
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized,
            memo: Map::new(),
            ..SManga::default()
        }
    }

    fn alt_titles(&self) -> Vec<String> {
        let Some(raw) = self.alter.as_deref() else {
            return Vec::new();
        };
        let names = unescape_entities(raw);
        let split_by_sep: Vec<&str> = TITLE_SEPARATOR
            .as_ref()
            .map_or_else(Vec::new, |re| re.split(&names).collect());
        let parts: Vec<&str> = if split_by_sep.len() > 1 {
            split_by_sep
        } else {
            names.split(", ").collect()
        };
        let main_title = self.title.trim().to_lowercase();
        let mut seen = Vec::new();
        let mut seen_lower = Vec::new();
        for part in parts {
            let trimmed = part.trim();
            let lower = trimmed.to_lowercase();
            if trimmed.chars().any(char::is_alphanumeric)
                && lower != main_title
                && !seen_lower.contains(&lower)
            {
                seen_lower.push(lower);
                seen.push(trimmed.to_owned());
            }
        }
        seen
    }

    fn names(&self, kind: &str) -> Vec<String> {
        self.taxonomies
            .iter()
            .map(|rel| &rel.taxonomy)
            .filter(|tax| tax.kind == kind && tax.name != "Unknown")
            .map(|tax| tax.name.clone())
            .collect()
    }

    pub(crate) fn newest_chapters(&self) -> Map<String, Value> {
        let mut map = Map::new();
        if !self.chapters.is_empty()
            && let Ok(value) = serde_json::to_value(&self.chapters)
        {
            map.insert(NEWEST_CHAPTERS.to_owned(), value);
        }
        map
    }

    pub(crate) fn to_schapters(&self, manga: &SManga) -> Vec<SChapter> {
        let newest: Vec<ChapterDto> = manga
            .memo
            .get(NEWEST_CHAPTERS)
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .unwrap_or_default();
        let mut seen = HashSet::new();
        let mut combined: Vec<(f64, &ChapterDto)> = self
            .chapters
            .iter()
            .chain(newest.iter())
            .filter_map(|chapter| {
                let number = chapter.number()?;
                let bits = number.to_bits();
                seen.insert(bits).then_some((number, chapter))
            })
            .collect();
        combined.sort_by(|(a, _), (b, _)| b.total_cmp(a));
        combined
            .into_iter()
            .map(|(number, chapter)| chapter.to_schapter(&manga.url, number))
            .collect()
    }
}

#[derive(Deserialize)]
struct TaxonomyRelationDto {
    taxonomy: TaxonomyDto,
}

#[derive(Deserialize)]
struct TaxonomyDto {
    name: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct ChapterDto {
    chapter: Value,
    #[serde(rename = "created_at", default)]
    created_at: Option<String>,
}

impl ChapterDto {
    fn content(&self) -> String {
        match &self.chapter {
            Value::String(text) => text.clone(),
            Value::Number(num) => num.to_string(),
            Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => String::new(),
        }
    }

    fn number(&self) -> Option<f64> {
        match &self.chapter {
            Value::Number(num) => num.as_f64(),
            Value::String(text) => text.parse::<f64>().ok(),
            Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
        }
    }

    fn to_schapter(&self, manga_url: &str, number: f64) -> SChapter {
        let content = self.content();
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter::chapter_number is f32 in suwayomi_source_api"
        )]
        let chapter_number = number as f32;
        let date_upload = self
            .created_at
            .as_deref()
            .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
            .map_or(0, |dt| dt.timestamp_millis());
        SChapter {
            url: format!("{manga_url}/chapter-{content}"),
            name: format!("Chapter {content}"),
            chapter_number,
            date_upload,
            number: Some(chapter_number_string(number)),
            ..SChapter::default()
        }
    }
}

pub(crate) fn unescape_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let sentinel = '\u{E000}';
    let escaped = input.replace('<', &sentinel.to_string());
    let fragment = Html::parse_fragment(&escaped);
    let decoded: String = fragment.root_element().text().collect();
    decoded.replace(sentinel, "<")
}

pub(crate) fn proxied(raw: &str, proxy: &str) -> String {
    let url = if let Some(rest) = raw.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        raw.to_owned()
    };
    if url.contains("imgkomik.xyz") || url.contains("manhwature.com") {
        url
    } else if let Some((_, rest)) = url.split_once("://") {
        format!("{proxy}/{rest}")
    } else {
        format!("{proxy}/{url}")
    }
}
