use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;
use url::Url;

use ext_common::api::{SChapter, SManga, UpdateStrategy};

use crate::markdown::MarkdownDescription;

static SPACES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s+").ok());

#[derive(Deserialize)]
pub(crate) struct SeriesList {
    pub data: Vec<Series>,
    pub meta: Meta,
}

#[derive(Deserialize)]
pub(crate) struct Meta {
    #[serde(rename = "hasMore")]
    pub has_more: bool,
}

#[derive(Deserialize)]
pub(crate) struct Series {
    #[serde(rename = "urlSlug")]
    url_slug: String,
    title: String,
    #[serde(rename = "coverImage")]
    cover_image: Option<String>,
}

impl Series {
    pub(crate) fn to_smanga(&self, base_url: &str) -> SManga {
        SManga {
            url: self.url_slug.clone(),
            title: Some(self.title.clone()),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            thumbnail_url: resolve(base_url, self.cover_image.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct SeriesPage {
    pub series: SeriesDetails,
    pub chapters: Vec<Chapter>,
    #[serde(rename = "totalPages")]
    pub total_pages: i64,
}

#[derive(Deserialize)]
pub(crate) struct SeriesDetails {
    title: String,
    #[serde(default, rename = "altTitle")]
    alt_title: Option<String>,
    #[serde(default, rename = "originalTitle")]
    original_title: Option<String>,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default, rename = "coverImage")]
    cover_image: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    origin: Option<String>,
    #[serde(default)]
    genres: Vec<Name>,
    #[serde(default)]
    tags: Vec<Name>,
}

#[derive(Deserialize)]
struct Name {
    name: String,
}

impl SeriesDetails {
    pub(crate) fn to_smanga(&self, base_url: &str) -> SManga {
        let genre = join_names(&self.genres);
        let mut description = MarkdownDescription::default();
        description.description(self.description.as_deref());
        description.field("Type", capitalize(self.kind.as_deref()).as_deref());
        description.field("Origin", capitalize(self.origin.as_deref()).as_deref());
        description.field_list(
            "Tags",
            &self
                .tags
                .iter()
                .map(|tag| tag.name.clone())
                .collect::<Vec<_>>(),
        );
        let titles: Vec<String> = self
            .alt_title
            .iter()
            .chain(self.original_title.iter())
            .chain(self.aliases.iter())
            .cloned()
            .collect();
        description.alt_titles(&titles, "Alternative Names");
        SManga {
            url: String::new(),
            title: Some(self.title.clone()),
            artist: None,
            author: None,
            original_language: self
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            alt_titles: titles,
            extra_info: [
                ("Type", capitalize(self.kind.as_deref())),
                ("Origin", capitalize(self.origin.as_deref())),
                ("Tags", Some(join_names(&self.tags))),
            ]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|v| !v.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.into(),
                        value,
                    })
            })
            .collect(),
            description: description.build(),
            genre: (!genre.is_empty()).then_some(genre),
            status: match self.status.as_deref() {
                Some("ONGOING") => 1,
                Some("COMPLETED") => 2,
                Some("HIATUS") => 6,
                Some("DROPPED") => 7,
                _ => 0,
            },
            thumbnail_url: resolve(base_url, self.cover_image.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

fn join_names(names: &[Name]) -> String {
    names
        .iter()
        .map(|name| name.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn capitalize(value: Option<&str>) -> Option<String> {
    let value = value?.to_lowercase();
    let mut chars = value.chars();
    let first = chars.next()?;
    Some(format!("{}{}", first.to_uppercase(), chars.as_str()))
}

fn resolve(base_url: &str, path: Option<&str>) -> Option<String> {
    let path = path?;
    Url::parse(base_url)
        .ok()
        .and_then(|base| base.join(path).ok())
        .map(Into::into)
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    number: f64,
    #[serde(default)]
    title: Option<String>,
    #[serde(default = "accessible")]
    has_access: bool,
    #[serde(default, rename = "publishedAt")]
    published_at: Option<String>,
}

fn accessible() -> bool {
    true
}

impl Chapter {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter.chapter_number is f32 matching Tachiyomi"
    )]
    pub(crate) fn to_schapter(&self, series_slug: &str) -> SChapter {
        let number = self.number.to_string();
        let number = number.strip_suffix(".0").unwrap_or(&number).to_owned();
        let name = self
            .title
            .as_deref()
            .map(|title| {
                SPACES.as_ref().map_or_else(
                    || title.to_owned(),
                    |re| re.replace_all(title, " ").into_owned(),
                )
            })
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| format!("Chapter {number}"));
        SChapter {
            url: format!("/series/comic/{series_slug}/chapter/{number}"),
            name,
            number: Some(ext_common::metadata::chapter_number_string(self.number)),
            content_access: if self.has_access {
                ext_common::api::ContentAccess::Open
            } else {
                ext_common::api::ContentAccess::Locked
            },
            chapter_number: self.number as f32,
            scanlator: None,
            date_upload: self
                .published_at
                .as_deref()
                .map_or(0, crate::dates::parse_instant),
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterPages {
    pub pages: Vec<Page>,
}

#[derive(Deserialize)]
pub(crate) struct Page {
    #[serde(rename = "pageNumber")]
    number: i64,
    #[serde(rename = "imageUrl")]
    image_url: String,
    #[serde(default, rename = "isRedacted")]
    is_redacted: bool,
}

impl Page {
    pub(crate) fn visible_image(&self) -> Option<&str> {
        if self.is_redacted || self.image_url.is_empty() {
            return None;
        }
        Some(&self.image_url)
    }
}

pub(crate) fn sorted_pages(pages: &[Page]) -> Vec<&str> {
    let mut visible: Vec<(&i64, &str)> = pages
        .iter()
        .filter_map(|page| page.visible_image().map(|image| (&page.number, image)))
        .collect();
    visible.sort_by_key(|(number, _)| **number);
    visible.into_iter().map(|(_, image)| image).collect()
}
