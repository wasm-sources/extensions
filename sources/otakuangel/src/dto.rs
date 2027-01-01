use std::collections::HashSet;
use std::sync::LazyLock;

use chrono::DateTime;
use ext_common::api::{
    MangaUpdate, MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy,
};
use regex::Regex;
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

use crate::CDN;

#[derive(Deserialize)]
pub(crate) struct Popular {
    mangas: Vec<Manga>,
    pagination: Pagination,
}

impl Popular {
    pub(crate) fn into_page(self) -> MangasPage {
        manga_page(self.mangas, self.pagination.has_next)
    }
}

#[derive(Deserialize)]
pub(crate) struct Explore {
    chapters: Vec<Manga>,
    pagination: Pagination,
}

impl Explore {
    pub(crate) fn into_page(self) -> MangasPage {
        manga_page(self.chapters, self.pagination.has_next)
    }
}

#[derive(Deserialize)]
struct Pagination {
    #[serde(rename = "hasNext")]
    has_next: bool,
}

#[derive(Deserialize)]
pub(crate) struct Home {
    chapters: Vec<LatestChapter>,
    pagination: HomePagination,
}

impl Home {
    pub(crate) fn into_page(self) -> MangasPage {
        manga_page(
            self.chapters.into_iter().map(|chapter| chapter.manga),
            self.pagination.has_more_chapters,
        )
    }
}

#[derive(Deserialize)]
struct LatestChapter {
    manga: Manga,
}

#[derive(Deserialize)]
struct HomePagination {
    #[serde(rename = "hasMoreChapters")]
    has_more_chapters: bool,
}

fn manga_page(mangas: impl IntoIterator<Item = Manga>, has_next_page: bool) -> MangasPage {
    let mut seen = HashSet::new();
    let mangas = mangas
        .into_iter()
        .filter(|manga| !manga.is_novel() && seen.insert(manga.upload_id.content()))
        .map(Manga::into_manga)
        .collect();
    MangasPage {
        mangas,
        has_next_page,
    }
}

#[derive(Deserialize)]
pub(crate) struct Series {
    pub manga: Manga,
    lazy: Lazy,
}

impl Series {
    pub(crate) fn into_update(self, manga_id: &str) -> Result<MangaUpdate, SourceError> {
        let mut chapters = Vec::new();
        for chapter in self.lazy.chapters {
            chapters.extend(chapter.into_chapters(manga_id)?);
        }
        Ok(MangaUpdate {
            manga: self.manga.into_details(),
            chapters,
            related: None,
        })
    }
}

#[derive(Deserialize)]
struct Lazy {
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Primitive {
    Text(String),
    Number(serde_json::Number),
    Boolean(bool),
    Null,
}

impl Primitive {
    fn content(&self) -> String {
        match self {
            Self::Text(text) => text.clone(),
            Self::Number(number) => number.to_string(),
            Self::Boolean(boolean) => boolean.to_string(),
            Self::Null => "null".to_owned(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Manga {
    title: String,
    upload_id: Primitive,
    cover_url: Option<String>,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default, deserialize_with = "alt_names")]
    alt_names: Vec<String>,
    description: Option<String>,
    writer_illustrator: Option<String>,
    release_year: Option<i32>,
    uploadstatus: Option<String>,
}

const ALT_NAMES_ERROR: &str = "kotlinx.serialization.json.JsonDecodingException:";

fn alt_names<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    let value = Value::deserialize(deserializer)?;
    let kind = match value {
        Value::Array(_) => return serde_json::from_value(value).map_err(serde::de::Error::custom),
        Value::Object(_) => "JsonObject",
        Value::Null => "JsonNull",
        Value::Bool(_) | Value::Number(_) | Value::String(_) => "JsonLiteral",
    };
    Err(serde::de::Error::custom(format!(
        "{ALT_NAMES_ERROR} Expected JsonArray, but had {kind} as the serialized body of kotlin.collections.ArrayList at path: $.altNames\nJSON input: {value}"
    )))
}

impl Manga {
    pub(crate) fn is_novel(&self) -> bool {
        self.categories
            .iter()
            .any(|category| category == "Light Novel")
    }

    fn into_manga(self) -> SManga {
        SManga {
            url: self.upload_id.content(),
            title: Some(self.title),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            thumbnail_url: self.cover_url.map(|cover| format!("{CDN}/{cover}")),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    pub(crate) fn into_details(mut self) -> SManga {
        let description = description(
            self.description.as_deref(),
            self.release_year,
            &self.alt_names,
        );
        let genre = self.categories.join(", ");
        let status = match self.uploadstatus.as_deref() {
            Some("ongoing") => 1,
            Some("completed") => 2,
            Some("hiatus") => 6,
            Some("cancelled") => 5,
            _ => 0,
        };
        let author = self
            .writer_illustrator
            .take()
            .filter(|name| !name.trim().is_empty());
        SManga {
            author,
            description,
            genres: self.categories.clone(),
            alt_titles: self.alt_names.clone(),
            extra_info: [("Yayın yılı", self.release_year.map(|v| v.to_string()))]
                .into_iter()
                .filter_map(|(label, value)| {
                    value
                        .filter(|s| !s.trim().is_empty())
                        .map(|value| ext_common::api::ExtraInfo {
                            label: label.into(),
                            value,
                        })
                })
                .collect(),
            genre: (!genre.is_empty()).then_some(genre),
            status,
            initialized: true,
            ..self.into_manga()
        }
    }
}

fn description(text: Option<&str>, year: Option<i32>, titles: &[String]) -> Option<String> {
    let mut sections = Vec::new();
    if let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) {
        sections.push(escape_markdown(text));
    }
    if let Some(year) = year {
        sections.push(format!("**Yayın yılı:** {year}"));
    }
    let mut seen = HashSet::new();
    let titles: Vec<_> = titles
        .iter()
        .map(|title| title.trim())
        .filter(|title| !title.is_empty() && seen.insert(*title))
        .map(|title| format!("- {}", escape_markdown(title)))
        .collect();
    if !titles.is_empty() {
        sections.push(format!("**Alternatif isimler:**\n{}", titles.join("\n")));
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

fn escape_markdown(input: &str) -> String {
    static PATTERNS: LazyLock<[Option<Regex>; 4]> = LazyLock::new(|| {
        [
        Regex::new(r"(?mR)^[ \t]+").ok(),
        Regex::new(r"[\\*_\[\]<]").ok(),
        Regex::new(r"(?mR)^(?:>|#{1,6}(?:[ \t\r\n\x0B\x0C]|$)|[-+](?:[ \t\r\n\x0B\x0C]|$)|~{3}|[-=:|~][-=:|~ \t]*$)").ok(),
        Regex::new(r"(?mR)^([0-9]{1,9})([.)])([ \t\r\n\x0B\x0C]|$)").ok(),
    ]
    });
    let mut result = input.to_owned();
    for (regex, replacement) in PATTERNS.iter().zip(["", r"\$0", r"\$0", r"$1\$2$3"]) {
        if let Some(regex) = regex {
            result = regex.replace_all(&result, replacement).into_owned();
        }
    }
    if let Some(last) = result.rfind('`') {
        let before = result[..last].replace('`', "\\`");
        result.replace_range(..last, &before);
    }
    result
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterDto {
    chapter_number: Primitive,
    chapter_title: Option<String>,
    chapter_slug: String,
    created_at: Option<String>,
    versions: Vec<Version>,
}

impl ChapterDto {
    fn into_chapters(self, manga_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let number = self.chapter_number.content();
        let path = format!("{manga_id}/{number}-{}", self.chapter_slug);
        let name = self
            .chapter_title
            .filter(|title| !title.trim().is_empty())
            .map_or_else(
                || format!("Bölüm {number}"),
                |title| format!("Bölüm {number}: {title}"),
            );
        let date_upload = self.created_at.as_deref().map_or(0, parse_date);
        let chapter_number = number
            .parse()
            .map_err(|error: std::num::ParseFloatError| SourceError::Other(error.to_string()))?;
        Ok(self
            .versions
            .into_iter()
            .enumerate()
            .map(|(index, version)| SChapter {
                url: if index == 0 {
                    path.clone()
                } else {
                    format!("{path}?version={}", version.id)
                },
                name: name.clone(),
                date_upload,
                number: Some(ext_common::metadata::chapter_number_string(
                    number.parse::<f64>().unwrap_or(f64::NAN),
                )),
                scanlators: version.user.iter().map(|u| u.username.clone()).collect(),
                chapter_number,
                scanlator: version.user.map(|user| user.username),
                memo: Map::new(),
                ..Default::default()
            })
            .collect())
    }
}

fn parse_date(input: &str) -> i64 {
    DateTime::parse_from_rfc3339(input).map_or(0, |date| date.timestamp_millis())
}

#[derive(Deserialize)]
struct Version {
    #[serde(rename = "_id")]
    id: String,
    user: Option<User>,
}

#[derive(Deserialize)]
struct User {
    username: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Reader {
    chapter: ReaderChapter,
    requires_auth: bool,
    is_authenticated: bool,
}

impl Reader {
    pub(crate) fn into_pages(self, version: Option<&str>) -> Result<Vec<Page>, SourceError> {
        if self.requires_auth && !self.is_authenticated {
            return Ok(Vec::new());
        }
        let mut versions = self.chapter.versions.into_iter();
        let version = if let Some(id) = version {
            versions.find(|version| version.id == id).ok_or_else(|| {
                SourceError::Other("java.util.NoSuchElementException: Collection contains no element matching the predicate.".to_owned())
            })?
        } else {
            versions.next().ok_or_else(|| {
                SourceError::Other("java.util.NoSuchElementException: List is empty.".to_owned())
            })?
        };
        Ok(version
            .image_urls
            .unwrap_or_default()
            .into_iter()
            .enumerate()
            .map(|(index, path)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{CDN}/{path}")),
                music_key: None,
            })
            .collect())
    }
}

#[derive(Deserialize)]
struct ReaderChapter {
    versions: Vec<ReaderVersion>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReaderVersion {
    #[serde(rename = "_id")]
    id: String,
    image_urls: Option<Vec<String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_an_offset_instant_and_preserves_milliseconds() {
        assert_eq!(parse_date("1970-01-01T03:00:01.123999+03:00"), 1123);
        assert_eq!(parse_date("invalid"), 0);
    }

    #[test]
    fn escapes_plain_text_and_distinct_alternate_titles() {
        let titles = [" [title] ", "[title]", " "].map(str::to_owned);
        assert_eq!(
            description(Some("  *synopsis*\n  2. text"), Some(2001), &titles).as_deref(),
            Some(
                "\\*synopsis\\*\n2\\. text\n\n**Yayın yılı:** 2001\n\n**Alternatif isimler:**\n- \\[title\\]"
            )
        );
    }
}
