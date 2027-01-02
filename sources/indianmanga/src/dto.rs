use chrono::DateTime;
use ext_common::api::{ChapterStats, ContentAccess, MangaStats, SChapter, SManga};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::chapter_number_string;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct MangaListResponseDto {
    #[serde(default)]
    pub(crate) items: Vec<MangaDto>,
    #[serde(default)]
    pub(crate) total: usize,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    slug: String,
    title: String,
    synopsis: Option<String>,
    cover_image_url: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    genre: Option<String>,
    status: Option<String>,
    language: Option<String>,
    creator: Option<CreatorDto>,
    total_views: Option<i64>,
    total_likes: Option<i64>,
    subscriber_count: Option<i64>,
}

#[derive(Deserialize)]
struct CreatorDto {
    name: Option<String>,
    username: Option<String>,
}

impl MangaDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        let mut md = MarkdownDescription::default();
        if let Some(synopsis) = self.synopsis.as_deref() {
            md.description_text(synopsis);
        }
        let author = self
            .creator
            .as_ref()
            .and_then(|creator| {
                creator
                    .name
                    .as_deref()
                    .filter(|value| !value.trim().is_empty())
                    .or(creator.username.as_deref())
            })
            .map(str::to_owned);
        let genres = if self.genres.is_empty() {
            self.genre.clone().into_iter().collect()
        } else {
            self.genres.clone()
        };
        let status = match self.status.as_deref().map(str::to_lowercase).as_deref() {
            Some("ongoing") => 1,
            Some("completed") => 2,
            Some("hiatus") => 6,
            Some("cancelled" | "canceled") => 5,
            _ => 0,
        };
        let language = match self.language.as_deref().map(str::to_lowercase).as_deref() {
            Some("en") => Some("en".to_owned()),
            Some("hi") => Some("hi".to_owned()),
            Some("hinglish") => Some("hi-Latn".to_owned()),
            _ => None,
        };
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_image_url.clone(),
            description: md.build(),
            author,
            genres,
            status,
            language,
            stats: MangaStats {
                views: self.total_views,
                likes: self.total_likes,
                followers: self.subscriber_count,
            },
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterListResponseDto {
    #[serde(default)]
    pub(crate) items: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub(crate) chapter_number: f64,
    title: Option<String>,
    #[serde(default = "default_true")]
    is_free: bool,
    #[serde(default)]
    is_premium: bool,
    #[serde(default)]
    pub(crate) is_hidden: bool,
    published_at: Option<String>,
    early_access_until: Option<String>,
    view_count: Option<i64>,
    like_count: Option<i64>,
}

const fn default_true() -> bool {
    true
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self, slug: &str, now_ms: i64) -> SChapter {
        let formatted_number = chapter_number_string(self.chapter_number);
        let name = self
            .title
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map_or_else(|| format!("Chapter {formatted_number}"), str::to_owned);
        let early_access_ms = parse_instant(self.early_access_until.as_deref());
        let content_access = if early_access_ms > 0 && early_access_ms > now_ms {
            ContentAccess::Scheduled {
                unlock_at_ms: early_access_ms,
            }
        } else if self.is_premium && !self.is_free {
            ContentAccess::Locked
        } else {
            ContentAccess::Open
        };
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter chapter_number is f32 in the protocol"
        )]
        let chapter_number = self.chapter_number as f32;
        SChapter {
            url: format!("{slug}/{formatted_number}"),
            name,
            chapter_number,
            number: Some(formatted_number),
            date_upload: parse_instant(self.published_at.as_deref()),
            content_access,
            stats: ChapterStats {
                views: self.view_count,
                likes: self.like_count,
            },
            ..Default::default()
        }
    }
}

fn parse_instant(value: Option<&str>) -> i64 {
    value
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map_or(0, |dt| dt.timestamp_millis())
}

#[derive(Deserialize)]
pub(crate) struct ChapterPanelsPropsDto {
    #[serde(default)]
    pub(crate) panels: Vec<ChapterPanelDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterPanelDto {
    #[serde(default)]
    pub(crate) panel_order: i32,
    pub(crate) image_url: String,
}
