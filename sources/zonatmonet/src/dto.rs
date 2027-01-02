use chrono::NaiveDateTime;
use ext_common::api::{
    ContentRating, Page, SChapter, SManga, STATUS_CANCELLED, STATUS_COMPLETED, STATUS_ON_HIATUS,
    STATUS_ONGOING, STATUS_UNKNOWN,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use scraper::Html;
use serde::{Deserialize, Deserializer};

use crate::filters::{DEMOGRAPHIES, GENRES, STATUSES, TYPES, lookup_term};

const NO_OVERVIEW: &str = "Información no completada";
const CDN_URL: &str = "https://cdn.zonatmo.to/manga";

#[derive(Deserialize)]
pub(crate) struct DataDto<T> {
    pub(crate) data: T,
}

#[derive(Deserialize)]
pub(crate) struct ListDto<T> {
    pub(crate) items: Vec<T>,
    pub(crate) pagination: PaginationDto,
}

#[derive(Deserialize)]
pub(crate) struct PaginationDto {
    #[serde(rename = "has_next")]
    pub(crate) has_next: bool,
    #[serde(rename = "total_pages")]
    pub(crate) total_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    slug: String,
    title: String,
    subtitle: String,
    #[serde(rename = "alt_titles")]
    alt_titles: Vec<String>,
    synonyms: Vec<SynonymDto>,
    overview: String,
    cover: Option<String>,
    author: Vec<NameDto>,
    #[serde(deserialize_with = "de_f64")]
    score: f64,
    #[serde(rename = "is_erotic")]
    is_erotic: Option<i32>,
    types: Vec<i32>,
    demography: Vec<i32>,
    genres: Vec<i32>,
    status: Vec<i32>,
}

#[derive(Deserialize)]
struct SynonymDto {
    text: String,
}

#[derive(Deserialize)]
struct NameDto {
    name: String,
}

impl MangaDto {
    pub(crate) fn to_s_manga(&self, base_url: &str, initialized: bool) -> SManga {
        let unescaped_title = unescape_entities(&self.title);
        let title_lower = unescaped_title.to_lowercase();
        let mut alt_titles: Vec<String> = Vec::new();
        for item in self
            .alt_titles
            .iter()
            .map(String::as_str)
            .chain(self.synonyms.iter().map(|s| s.text.as_str()))
            .chain(std::iter::once(self.subtitle.as_str()))
        {
            let trimmed = item.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed.to_lowercase() != title_lower
                && !alt_titles.iter().any(|existing| existing == trimmed)
            {
                alt_titles.push(trimmed.to_owned());
            }
        }

        let author_joined = self
            .author
            .iter()
            .map(|a| unescape_entities(&a.name))
            .collect::<Vec<_>>()
            .join(", ");
        let author = (!author_joined.is_empty()).then_some(author_joined);

        let status = match self.status.iter().find_map(|&id| lookup_term(STATUSES, id)) {
            Some("Publicándose") => STATUS_ONGOING,
            Some("Finalizado") => STATUS_COMPLETED,
            Some("Pausado") => STATUS_ON_HIATUS,
            Some("Cancelado") => STATUS_CANCELLED,
            _ => STATUS_UNKNOWN,
        };

        let original_language = self
            .types
            .iter()
            .find_map(|&id| lookup_term(TYPES, id).and_then(comic_type_language))
            .map(str::to_owned);

        let content_rating = (self.is_erotic == Some(1)).then_some(ContentRating::Adults);
        let rating = (self.score > 0.0)
            .then(|| rating_from_scale(self.score, 10.0, None))
            .flatten();

        let unescaped_overview = unescape_entities(&self.overview);
        let mut md = MarkdownDescription::default();
        if unescaped_overview != NO_OVERVIEW {
            md.description_text(&unescaped_overview);
        }
        let description = md.build();

        let mut genres = Vec::new();
        for label in self
            .types
            .iter()
            .filter_map(|&id| lookup_term(TYPES, id))
            .chain(
                self.demography
                    .iter()
                    .filter_map(|&id| lookup_term(DEMOGRAPHIES, id)),
            )
            .chain(self.genres.iter().filter_map(|&id| lookup_term(GENRES, id)))
        {
            if !genres.iter().any(|existing| existing == label) {
                genres.push(label.to_owned());
            }
        }

        SManga {
            url: self.slug.clone(),
            title: Some(unescaped_title),
            alt_titles,
            thumbnail_url: self
                .cover
                .as_deref()
                .map(|cover| format!("{base_url}/wp-content/uploads{cover}")),
            author,
            status,
            original_language,
            content_rating,
            rating,
            description,
            genres,
            initialized,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    id: i32,
    slug: String,
    #[serde(rename = "chapter_number", deserialize_with = "de_f64")]
    number: f64,
    title: String,
    #[serde(rename = "release_date")]
    release_date: Option<String>,
    group: Option<NameDto>,
}

impl ChapterDto {
    pub(crate) fn to_s_chapter(&self, manga_slug: &str) -> SChapter {
        let suffix = self
            .title
            .rsplit_once("Capítulo ")
            .map_or(self.title.as_str(), |(_, after)| after);
        let own_title = (suffix.parse::<f64>().ok() != Some(self.number))
            .then_some(self.title.as_str())
            .filter(|text| !text.is_empty());
        let number_str = chapter_number_string(self.number);
        let name = match own_title {
            Some(title) => format!("Capítulo {number_str} - {title}"),
            None => format!("Capítulo {number_str}"),
        };
        let date_upload = self
            .release_date
            .as_deref()
            .and_then(|raw| NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S").ok())
            .map_or(0, |dt| dt.and_utc().timestamp_millis());
        SChapter {
            url: format!("{manga_slug}/{}#{}", self.slug, self.id),
            name,
            chapter_number: self.number.to_string().parse().unwrap_or(-1.0),
            number: Some(number_str),
            scanlators: self
                .group
                .as_ref()
                .map_or_default(|group| vec![group.name.clone()]),
            date_upload,
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ReaderDto {
    pub(crate) chapter: PagesDto,
}

#[derive(Deserialize)]
pub(crate) struct PagesDto {
    jit: String,
    images: Vec<ImageDto>,
}

#[derive(Deserialize)]
struct ImageDto {
    #[serde(rename = "image_url")]
    file_name: String,
    #[serde(rename = "page_number")]
    number: i32,
}

impl PagesDto {
    pub(crate) fn to_pages(&self) -> Vec<Page> {
        let mut sorted: Vec<&ImageDto> = self.images.iter().collect();
        sorted.sort_by_key(|image| image.number);
        sorted
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(0),
                url: String::new(),
                image_url: Some(format!("{CDN_URL}/{}/{}", self.jit, image.file_name)),
                music_key: None,
            })
            .collect()
    }
}

fn unescape_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let sentinel = '\u{E000}';
    let escaped = input.replace('<', &sentinel.to_string());
    let fragment = Html::parse_fragment(&escaped);
    let decoded: String = fragment.root_element().text().collect();
    decoded.replace(sentinel, "<")
}

fn de_f64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Value {
        Num(f64),
        Str(String),
    }
    match Value::deserialize(deserializer)? {
        Value::Num(v) => Ok(v),
        Value::Str(s) => s.trim().parse::<f64>().map_err(serde::de::Error::custom),
    }
}
