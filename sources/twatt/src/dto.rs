use std::sync::LazyLock;

use chrono::DateTime;
use ext_common::api::{
    ChapterStats, ContentAccess, ContentRating, MangaStats, Page, SChapter, SManga,
    STATUS_COMPLETED, STATUS_ON_HIATUS, STATUS_ONGOING, STATUS_UNKNOWN, SourceError,
    UpdateStrategy,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use regex::Regex;
use serde::Deserialize;
use serde_json::Map;

pub(crate) const COVER_FRAGMENT: &str = "cover";

static NUMBER_TITLE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:Chapitre|Episode) [\d.]+$").ok());

#[derive(Deserialize)]
pub(crate) struct ProjectListDto {
    pub(crate) projects: Vec<ProjectDto>,
}

#[derive(Deserialize)]
pub(crate) struct LatestDto {
    pub(crate) chapters: Vec<LatestChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct LatestChapterDto {
    pub(crate) project: ProjectDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectDto {
    pub(crate) id: String,
    #[serde(rename = "type")]
    pub(crate) kind: String,
    pub(crate) status: String,
    pub(crate) read_count: i64,
    title: String,
    original_title: Option<String>,
    genre: String,
    description: Option<String>,
    cover_image: Option<String>,
    public_rating: f64,
    public_rating_count: i32,
}

impl ProjectDto {
    pub(crate) fn is_novel(&self) -> bool {
        self.kind == "light-novel"
    }

    pub(crate) fn matches(&self, query: &str) -> bool {
        let needle = query.to_lowercase();
        [
            Some(self.title.as_str()),
            self.original_title.as_deref(),
            self.description.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|text| text.to_lowercase().contains(&needle))
    }

    pub(crate) fn cover_url(&self, base_url: &str) -> Result<String, SourceError> {
        let cover = self
            .cover_image
            .as_deref()
            .ok_or_else(|| SourceError::Other("missing cover image".to_owned()))?;
        Ok(to_image_url(cover, base_url))
    }

    pub(crate) fn to_smanga(&self, base_url: &str) -> SManga {
        let alt_titles = self
            .original_title
            .as_ref()
            .filter(|alt| !alt.trim().is_empty() && *alt != &self.title)
            .cloned()
            .into_iter()
            .collect();
        let thumbnail_url = self.cover_image.as_deref().map(|cover| {
            if cover.starts_with("data:") {
                format!("{base_url}/api/series/{}#{COVER_FRAGMENT}", self.id)
            } else {
                to_image_url(cover, base_url)
            }
        });
        let description = self.description.as_deref().and_then(|text| {
            let mut builder = MarkdownDescription::default();
            builder.description_text(text);
            builder.build()
        });
        let rating = if self.public_rating_count > 0 {
            rating_from_scale(self.public_rating, 5.0, Some(self.public_rating_count))
        } else {
            None
        };
        SManga {
            url: format!("/serie/{}", self.id),
            title: Some(self.title.clone()),
            thumbnail_url,
            artist: None,
            author: None,
            description,
            genre: None,
            status: map_status(&self.status),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            alt_titles,
            original_language: comic_type_language(&self.kind).map(str::to_owned),
            content_rating: (self.genre == "Adulte").then_some(ContentRating::Adults),
            rating,
            genres: vec![self.genre.clone(), capitalize_first(&self.kind)],
            stats: MangaStats {
                views: Some(self.read_count),
                likes: None,
                followers: None,
            },
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesDto {
    pub(crate) project: ProjectDto,
    main_team: Option<TeamDto>,
    chapters: Vec<ChapterDto>,
}

impl SeriesDto {
    pub(crate) fn to_schapter_list(&self) -> Result<Vec<SChapter>, SourceError> {
        let team = self.main_team.as_ref().map(|item| item.name.as_str());
        self.chapters
            .iter()
            .map(|chapter| chapter.to_schapter(team))
            .collect()
    }
}

#[derive(Deserialize)]
pub(crate) struct TeamDto {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    id: String,
    number: f64,
    title: Option<String>,
    access_type: String,
    free_at: Option<String>,
    read_count: i64,
    released_at: String,
}

impl ChapterDto {
    fn to_schapter(&self, team: Option<&str>) -> Result<SChapter, SourceError> {
        let number_str = chapter_number_string(self.number);
        let mut parts = vec![format!("Chapitre {number_str}")];
        if let Some(title) = self.title.as_deref()
            && !title.trim().is_empty()
            && !is_number_title(title)
        {
            parts.push(title.to_owned());
        }
        let content_access = if self.access_type == "normal" {
            ContentAccess::Open
        } else if let Some(free_at) = self.free_at.as_deref() {
            let unlock_at_ms = parse_iso_millis(free_at)
                .ok_or_else(|| SourceError::Other(format!("invalid freeAt: {free_at}")))?;
            ContentAccess::Scheduled { unlock_at_ms }
        } else {
            ContentAccess::Locked
        };
        Ok(SChapter {
            url: format!("/chapitre/{}", self.id),
            name: parts.join(" - "),
            chapter_number: f64_to_f32(self.number),
            scanlator: None,
            date_upload: parse_iso_millis(&self.released_at).unwrap_or(0),
            memo: Map::new(),
            number: Some(number_str),
            scanlators: team.map_or_else(Vec::new, |name| vec![name.to_owned()]),
            content_access,
            stats: ChapterStats {
                views: Some(self.read_count),
                likes: None,
            },
            ..Default::default()
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct ReaderDto {
    pub(crate) chapter: ReaderChapterDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReaderChapterDto {
    pub(crate) project_id: String,
    images: Vec<String>,
}

impl ReaderChapterDto {
    pub(crate) fn to_pages(&self, base_url: &str) -> Vec<Page> {
        self.images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(to_image_url(image, base_url)),
                music_key: None,
            })
            .collect()
    }
}

fn to_image_url(raw: &str, base_url: &str) -> String {
    if let Some(rest) = raw.strip_prefix("data:") {
        format!("https://127.0.0.1/?{rest}")
    } else if raw.starts_with("http") {
        raw.to_owned()
    } else {
        format!("{base_url}{raw}")
    }
}

fn map_status(status: &str) -> i32 {
    match status {
        "ongoing" => STATUS_ONGOING,
        "completed" => STATUS_COMPLETED,
        "paused" => STATUS_ON_HIATUS,
        _ => STATUS_UNKNOWN,
    }
}

fn capitalize_first(input: &str) -> String {
    let mut chars = input.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = first.to_uppercase().to_string();
    out.push_str(chars.as_str());
    out
}

fn is_number_title(title: &str) -> bool {
    NUMBER_TITLE
        .as_ref()
        .is_some_and(|regex| regex.is_match(title))
}

fn parse_iso_millis(value: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "Source API represents chapter_number as f32"
)]
const fn f64_to_f32(value: f64) -> f32 {
    value as f32
}
