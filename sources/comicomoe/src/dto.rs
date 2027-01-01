use std::collections::HashSet;

use chrono::DateTime;
use ext_common::api::{SChapter, SManga};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::markdown::{Description, distinct};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaListDto {
    pub items: Vec<MangaDto>,
    pub total: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDto {
    pub id: String,
    pub title: String,
    pub cover_url: Option<String>,
    pub status: String,
    pub content_rating: String,
    pub format: String,
    pub year: Option<i64>,
    #[serde(default)]
    pub tags: Vec<NameDto>,
    #[serde(default)]
    pub comick_tags: Vec<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub alt_titles: Vec<TitleDto>,
    #[serde(default)]
    pub authors: Vec<AuthorDto>,
    pub demographic: Option<String>,
    #[serde(default)]
    pub links: Vec<LinkDto>,
    pub original_language: Option<String>,
    pub source_id: Option<String>,
    pub source_manga_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MetadataDto {
    pub provider_name: String,
    pub url: Option<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub alt_titles: Vec<TitleDto>,
    #[serde(default)]
    pub genres: Vec<NameDto>,
    #[serde(default)]
    pub tags: Vec<NameDto>,
    pub demographic: Option<String>,
    pub rating: Option<f64>,
    pub rating_count: Option<i64>,
    pub follow_count: Option<i64>,
    #[serde(default)]
    pub publishers: Vec<String>,
    #[serde(default)]
    pub links: Vec<LinkDto>,
}

#[derive(Deserialize)]
pub(crate) struct NameDto {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct TitleDto {
    pub title: String,
}

#[derive(Deserialize)]
pub(crate) struct AuthorDto {
    pub name: String,
    pub role: String,
}

#[derive(Deserialize)]
pub(crate) struct LinkDto {
    pub label: String,
    pub url: String,
}

#[derive(Deserialize)]
pub(crate) struct AuthorTitlesDto {
    pub titles: Vec<MangaDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderDto {
    pub source_id: String,
    pub name: String,
    pub readable_chapter_count: i64,
}

#[derive(Deserialize)]
pub(crate) struct ChapterListDto {
    pub items: Vec<ChapterDto>,
    pub total: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    pub id: String,
    pub title: Option<String>,
    pub volume: Option<String>,
    pub number: Option<String>,
    pub scanlation_group: Option<String>,
    pub published_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterInfoDto {
    pub chapter: ChapterMangaDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterMangaDto {
    pub manga_id: String,
}

#[derive(Deserialize)]
pub(crate) struct AccessDto {
    pub token: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OpenBody<'a> {
    pub proxy_method: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reader_source_id: Option<&'a str>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionDto {
    pub session_id: String,
    pub reader_source_id: String,
    pub pages: Vec<String>,
    pub drm_data: Vec<Option<String>>,
}

impl MangaDto {
    pub(crate) fn to_smanga(&self, base: &Url, metadata: Option<&MetadataDto>) -> SManga {
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .cover_url
                .as_deref()
                .and_then(|path| cover_url(base, path)),
            author: join_role(&self.authors, "author"),
            artist: join_role(&self.authors, "artist"),
            description: self.description_text(metadata),
            genre: self.genre_text(metadata),
            status: self.status_code(),
            ..SManga::default()
        }
    }

    fn status_code(&self) -> i32 {
        match self.status.as_str() {
            "ongoing" => STATUS_ONGOING,
            "completed" => STATUS_COMPLETED,
            "hiatus" => STATUS_ON_HIATUS,
            "cancelled" => STATUS_CANCELLED,
            _ => STATUS_UNKNOWN,
        }
    }

    fn genre_text(&self, metadata: Option<&MetadataDto>) -> Option<String> {
        let demographic = self
            .demographic
            .as_deref()
            .or_else(|| metadata.and_then(|meta| meta.demographic.as_deref()));
        let tags = names_or(&self.tags, metadata.map(|meta| meta.genres.as_slice()));
        let extra = if self.comick_tags.is_empty() {
            metadata.map_or_else(Vec::new, |meta| names(&meta.tags))
        } else {
            self.comick_tags.clone()
        };
        let genres = distinct(
            std::iter::once(capitalize(&self.format))
                .chain(demographic.map(capitalize))
                .chain(tags)
                .chain(extra)
                .collect(),
        );
        (!genres.is_empty()).then(|| genres.join(", "))
    }

    fn description_text(&self, metadata: Option<&MetadataDto>) -> Option<String> {
        let mut text = Description::default();
        let votes = metadata.and_then(|meta| meta.rating_count);
        let rating = metadata
            .and_then(|meta| meta.rating)
            .filter(|_| votes.unwrap_or(0) > 0);
        text.rating(rating, votes);
        text.info(&[
            self.year.map(|year| year.to_string()),
            Some(capitalize(&self.content_rating)),
            self.original_language.as_deref().map(language_name),
            metadata.map(|meta| meta.publishers.join(", ")),
            metadata
                .and_then(|meta| meta.follow_count)
                .map(|count| format!("{count} follows")),
        ]);
        text.description(
            metadata
                .and_then(|meta| meta.description.as_deref())
                .filter(|description| !description.trim().is_empty())
                .or(self.description.as_deref()),
        );
        text.alt_titles(&self.alt_titles_for(metadata));
        text.links(&self.links_for(metadata));
        text.build()
    }

    fn alt_titles_for(&self, metadata: Option<&MetadataDto>) -> Vec<String> {
        if self.alt_titles.is_empty() {
            metadata.map_or_else(Vec::new, |meta| titles(&meta.alt_titles))
        } else {
            titles(&self.alt_titles)
        }
    }

    fn links_for(&self, metadata: Option<&MetadataDto>) -> Vec<(String, String)> {
        let mut links: Vec<(String, String)> = self
            .links
            .iter()
            .map(|link| (link.label.clone(), link.url.clone()))
            .collect();
        if let Some(meta) = metadata {
            links.extend(
                meta.links
                    .iter()
                    .map(|link| (link.label.clone(), link.url.clone())),
            );
            if let Some(url) = &meta.url {
                links.push((meta.provider_name.clone(), url.clone()));
            }
        }
        if let Some(id) = self
            .source_manga_id
            .as_deref()
            .filter(|_| self.source_id.as_deref() == Some("mangadex"))
        {
            links.push((
                "MangaDex".to_owned(),
                format!("https://mangadex.org/title/{id}"),
            ));
        }
        let mut seen = HashSet::new();
        links.retain(|(_, url)| seen.insert(host_or_url(url)));
        links
    }
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self, provider: &str) -> SChapter {
        SChapter {
            url: self.id.clone(),
            name: self.chapter_name(),
            chapter_number: self
                .number
                .as_deref()
                .and_then(|number| number.parse::<f32>().ok())
                .unwrap_or(-1.0),
            date_upload: self
                .published_at
                .as_deref()
                .and_then(|date| DateTime::parse_from_rfc3339(date).ok())
                .map_or(0, |date| date.timestamp_millis()),
            scanlator: Some(self.scanlators(provider)),
            ..SChapter::default()
        }
    }

    fn chapter_name(&self) -> String {
        let mut name = String::new();
        if let Some(volume) = &self.volume {
            name.push_str("Vol. ");
            name.push_str(volume);
            name.push(' ');
        }
        if let Some(number) = &self.number {
            name.push_str("Ch. ");
            name.push_str(number);
        }
        match (&self.title, name.is_empty()) {
            (Some(title), true) => name.push_str(title),
            (Some(title), false) => {
                name.push_str(" - ");
                name.push_str(title);
            }
            (None, _) => {}
        }
        if name.is_empty() {
            name.push_str("Oneshot");
        }
        name.trim().to_owned()
    }

    fn scanlators(&self, provider: &str) -> String {
        let mut groups = Vec::new();
        if let Some(group) = &self.scanlation_group {
            groups.push(group.trim().to_owned());
        }
        groups.push(provider.to_owned());
        distinct(groups).join(", ")
    }
}

fn names(items: &[NameDto]) -> Vec<String> {
    items.iter().map(|item| item.name.clone()).collect()
}

fn names_or(primary: &[NameDto], fallback: Option<&[NameDto]>) -> Vec<String> {
    if primary.is_empty() {
        names(fallback.unwrap_or_default())
    } else {
        names(primary)
    }
}

fn titles(items: &[TitleDto]) -> Vec<String> {
    items.iter().map(|item| item.title.clone()).collect()
}

fn join_role(authors: &[AuthorDto], role: &str) -> Option<String> {
    let names: Vec<&str> = authors
        .iter()
        .filter(|author| author.role == role)
        .map(|author| author.name.as_str())
        .collect();
    let joined = names.join(", ");
    (!joined.is_empty()).then_some(joined)
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn cover_url(base: &Url, path: &str) -> Option<String> {
    let mut url = base.join(path).ok()?;
    if url.host_str() == base.host_str() {
        url.set_query(Some("size=512"));
    }
    Some(url.to_string())
}

fn host_or_url(url: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_owned))
        .unwrap_or_else(|| url.to_owned())
}

fn language_name(code: &str) -> String {
    let name = match code {
        "ja" => "Japanese",
        "ko" => "Korean",
        "zh" => "Chinese",
        "en" => "English",
        "fr" => "French",
        "de" => "German",
        "es" => "Spanish",
        "it" => "Italian",
        "pt" => "Portuguese",
        "ru" => "Russian",
        "vi" => "Vietnamese",
        "th" => "Thai",
        "id" => "Indonesian",
        "ms" => "Malay",
        "tl" => "Tagalog",
        "ar" => "Arabic",
        "hi" => "Hindi",
        "tr" => "Turkish",
        "pl" => "Polish",
        "nl" => "Dutch",
        _ => code,
    };
    name.to_owned()
}
