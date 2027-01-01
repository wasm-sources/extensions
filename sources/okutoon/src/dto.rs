use chrono::NaiveDateTime;
use chrono_tz::Europe::Istanbul;
use ext_common::api::{SChapter, SManga, UpdateStrategy};
use ext_common::markdown::{MarkdownDescription, escape_markdown};
use serde::Deserialize;
use serde_json::Map;

use crate::BASE_URL;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;
const DATE_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

#[derive(Deserialize)]
pub(crate) struct SeriesListResponse {
    pub data: Vec<SeriesDto>,
    pub meta: ListMetaDto,
}

#[derive(Deserialize)]
pub(crate) struct ListMetaDto {
    pub page: i64,
    #[serde(rename = "total_pages")]
    pub total_pages: i64,
}

#[derive(Deserialize)]
pub(crate) struct SeriesDto {
    pub slug: String,
    pub title: String,
    #[serde(rename = "cover_url")]
    pub cover_url: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesResponse {
    pub data: SeriesDetailsDto,
}

#[derive(Deserialize)]
pub(crate) struct SeriesDetailsDto {
    pub slug: String,
    pub title: String,
    #[serde(rename = "cover_url")]
    pub cover_url: Option<String>,
    #[serde(rename = "alt_title")]
    pub alt_title: Option<String>,
    pub author: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub status: Option<String>,
    #[serde(rename = "description_html")]
    pub description_html: Option<String>,
    #[serde(rename = "rating_avg")]
    pub rating_avg: Option<f64>,
    #[serde(rename = "rating_count", default)]
    pub rating_count: i64,
    #[serde(default)]
    pub categories: Vec<CategoryDto>,
    #[serde(rename = "format_tags", default)]
    pub format_tags: Vec<FormatTagDto>,
    #[serde(rename = "is_ai_translated", default)]
    pub is_ai_translated: bool,
    #[serde(rename = "source_credit")]
    pub source_credit: Option<SourceCreditDto>,
    pub chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct CategoriesResponse {
    pub data: Vec<CategoryDto>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct CategoryDto {
    pub name: String,
    pub slug: String,
}

#[derive(Deserialize)]
pub(crate) struct FormatTagDto {
    pub label: String,
}

#[derive(Deserialize)]
pub(crate) struct SourceCreditDto {
    pub name: String,
    pub url: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub slug: String,
    pub title: String,
    #[serde(rename = "sort_number")]
    pub sort_number: Option<f64>,
    #[serde(rename = "created_at")]
    pub created_at: Option<String>,
    #[serde(rename = "is_ai_translated", default)]
    pub is_ai_translated: bool,
}

#[derive(Deserialize)]
pub(crate) struct ChapterResponse {
    pub data: ChapterData,
}

#[derive(Deserialize)]
pub(crate) struct ChapterData {
    pub pages: Vec<PageDto>,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    #[serde(rename = "image_url")]
    pub image_url: String,
}

impl SeriesDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_url.clone(),
            author: None,
            artist: None,
            description: None,
            genre: None,
            status: STATUS_UNKNOWN,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

impl SeriesDetailsDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        let author = self.author.clone().filter(|author| author != "Bilinmiyor");
        let mut genres: Vec<String> = Vec::new();
        if let Some(kind) = self.kind.as_deref() {
            genres.push(capitalize(kind));
        }
        genres.extend(self.format_tags.iter().map(|tag| tag.label.clone()));
        genres.extend(self.categories.iter().map(|category| category.name.clone()));
        SManga {
            url: format!("/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_url.clone(),
            author,
            artist: None,
            original_language: self
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            rating: self
                .rating_avg
                .filter(|_| self.rating_count > 0)
                .and_then(|score| {
                    ext_common::metadata::rating_from_scale(
                        score,
                        5.0,
                        i32::try_from(self.rating_count).ok(),
                    )
                }),
            alt_titles: self
                .alt_title
                .iter()
                .flat_map(|v| v.split(" · "))
                .map(str::to_owned)
                .collect(),
            external_links: self
                .source_credit
                .iter()
                .filter_map(|s| {
                    Some(ext_common::api::ExternalLink {
                        label: s.name.clone(),
                        url: s.url.clone()?,
                        language: None,
                    })
                })
                .collect(),
            description: self.build_description(),
            genre: non_empty(genres.join(", ")),
            status: status_code(self.status.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    pub(crate) fn to_chapters(&self) -> Vec<SChapter> {
        let group = self
            .source_credit
            .as_ref()
            .map(|credit| credit.name.as_str());
        self.chapters
            .iter()
            .map(|chapter| chapter.to_schapter(&self.slug, self.is_ai_translated, group))
            .collect()
    }

    fn build_description(&self) -> Option<String> {
        let ai = self
            .is_ai_translated
            .then(|| escape_markdown("Yapay zeka çevirisi"));
        let mut markdown = MarkdownDescription::default();
        if let Some(html) = self.description_html.as_deref() {
            markdown.description_html(&strip_invisible(html), BASE_URL, false);
        }
        let alternatives: Vec<String> = self.alt_title.as_deref().map_or_else(Vec::new, |titles| {
            titles.split(" · ").map(str::to_owned).collect()
        });
        markdown.alt_titles(&alternatives, "Alternatif Adlar");
        let links: Vec<(String, String)> = self
            .source_credit
            .iter()
            .map(|credit| (credit.name.clone(), credit.url.clone().unwrap_or_default()))
            .collect();
        markdown.links(&links, "Kaynak");
        let mut sections = Vec::new();
        match (self.rating_line(), ai) {
            (Some(rating), Some(ai)) => sections.push(format!("{rating}\n{ai}")),
            (Some(rating), None) => sections.push(rating),
            (None, Some(ai)) => sections.push(ai),
            (None, None) => {}
        }
        sections.extend(markdown.build());
        (!sections.is_empty()).then(|| sections.join("\n\n"))
    }

    fn rating_line(&self) -> Option<String> {
        if self.rating_count <= 0 {
            return None;
        }
        let average = self.rating_avg.filter(|value| value.is_finite())?;
        Some(format!(
            "{} {} ({})",
            rating_stars(average, 5.0),
            rating_number(average),
            self.rating_count
        ))
    }
}

impl ChapterDto {
    pub(crate) fn to_schapter(
        &self,
        series_slug: &str,
        series_ai: bool,
        group: Option<&str>,
    ) -> SChapter {
        let name = if series_ai || self.is_ai_translated {
            format!("{} AI", self.title)
        } else {
            self.title.clone()
        };
        SChapter {
            url: format!("/{series_slug}/{}", self.slug),
            name,
            number: self
                .sort_number
                .map(ext_common::metadata::chapter_number_string),
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "Only the legacy chapter_number field requires f32"
            )]
            chapter_number: self.sort_number.map_or(-1.0, |v| v as f32),
            scanlator: group.map(str::to_owned),
            date_upload: self
                .created_at
                .as_deref()
                .and_then(parse_istanbul)
                .unwrap_or_default(),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

fn parse_istanbul(text: &str) -> Option<i64> {
    NaiveDateTime::parse_from_str(text, DATE_FORMAT)
        .ok()?
        .and_local_timezone(Istanbul)
        .earliest()
        .map(|date| date.timestamp_millis())
}

fn strip_invisible(text: &str) -> String {
    text.chars()
        .filter(|character| !matches!(character, '\u{200B}' | '\u{AD}'))
        .collect()
}

fn rating_number(rating: f64) -> String {
    let text = format!("{rating:.2}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn rating_stars(rating: f64, max: f64) -> String {
    let scaled = (rating * 10.0 / max - 0.5).ceil();
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the value is clamped to 0..=10 right after"
    )]
    let halves = (scaled as i32).clamp(0, 10);
    let full = usize::try_from(halves / 2).unwrap_or(0);
    let half = usize::try_from(halves % 2).unwrap_or(0);
    let empty = usize::try_from(5 - (halves + 1) / 2).unwrap_or(0);
    format!(
        "{}{}{}",
        "★".repeat(full),
        "✬".repeat(half),
        "☆".repeat(empty)
    )
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        Some("hiatus") => STATUS_ON_HIATUS,
        _ => STATUS_UNKNOWN,
    }
}
