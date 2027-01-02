use chrono::DateTime;
use ext_common::api::{
    ChapterStats, ContentRating, ExtraInfo, MangaStats, SChapter, SManga, SourceError,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::MANGA_SLUG;
use crate::filters::type_label;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
pub(crate) struct DataDto<T> {
    pub(crate) data: T,
}

#[derive(Deserialize)]
pub(crate) struct ListDto<T> {
    pub(crate) data: Vec<T>,
    meta: MetaDto,
}

impl<T> ListDto<T> {
    pub(crate) fn last_page(&self) -> i32 {
        self.meta.pagination.last_page
    }

    pub(crate) fn has_next_page(&self) -> bool {
        self.meta.pagination.current_page < self.meta.pagination.last_page
    }
}

#[derive(Deserialize)]
struct MetaDto {
    pagination: PaginationDto,
}

#[derive(Deserialize)]
struct PaginationDto {
    current_page: i32,
    last_page: i32,
}

#[derive(Deserialize)]
pub(crate) struct SeriesDto {
    slug: String,
    title: String,
    cover_url: Option<String>,
}

impl SeriesDto {
    pub(crate) fn into_smanga(self) -> SManga {
        SManga {
            url: self.slug,
            title: Some(self.title),
            thumbnail_url: self.cover_url,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct DetailsDto {
    slug: String,
    title: String,
    arabic_name: Option<String>,
    alternative_titles: Vec<String>,
    cover_url: Option<String>,
    banner_url: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    description: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    status: String,
    genres: Vec<GenreDto>,
    age_rating: Option<i32>,
    rating: RatingDto,
    views_count: i64,
    followers_count: i64,
    publication_year: Option<i32>,
    anilist: Option<AniListDto>,
}

impl DetailsDto {
    pub(crate) fn into_smanga(self) -> SManga {
        let mut alt_titles = Vec::with_capacity(self.alternative_titles.len() + 1);
        if let Some(arabic) = self.arabic_name {
            alt_titles.push(arabic);
        }
        for title in self.alternative_titles {
            if !alt_titles.contains(&title) {
                alt_titles.push(title);
            }
        }

        let mut desc = MarkdownDescription::default();
        if let Some(text) = self.description.as_deref() {
            desc.description_text(text);
        }

        let mut genres = Vec::with_capacity(self.genres.len() + 1);
        if let Some(label) = type_label(&self.kind) {
            genres.push(label.to_owned());
        }
        genres.extend(self.genres.into_iter().map(|genre| genre.name));

        let mut extra_info = Vec::new();
        if let Some(year) = self.publication_year {
            extra_info.push(ExtraInfo {
                label: "بدأ في".to_owned(),
                value: year.to_string(),
            });
        }
        if let Some(anilist) = self.anilist {
            let characters: Vec<String> = anilist
                .characters
                .into_iter()
                .map(|character| character.name)
                .filter(|name| !name.is_empty())
                .collect();
            if !characters.is_empty() {
                extra_info.push(ExtraInfo {
                    label: "الشخصيات".to_owned(),
                    value: characters.join(", "),
                });
            }
        }

        let rating = self
            .rating
            .average
            .and_then(|avg| rating_from_scale(avg, 10.0, Some(self.rating.count)));

        SManga {
            url: self.slug,
            title: Some(self.title),
            alt_titles,
            thumbnail_url: self.cover_url,
            banner: self.banner_url,
            author: self.author,
            artist: self.artist,
            description: desc.build(),
            genres,
            status: map_status(&self.status),
            original_language: comic_type_language(&self.kind).map(str::to_owned),
            content_rating: map_age_rating(self.age_rating),
            rating,
            stats: MangaStats {
                views: Some(self.views_count),
                likes: None,
                followers: Some(self.followers_count),
            },
            extra_info,
            initialized: true,
            ..SManga::default()
        }
    }
}

#[derive(Clone, Deserialize)]
pub(crate) struct GenreDto {
    pub(crate) slug: String,
    pub(crate) name: String,
}

#[derive(Deserialize)]
struct RatingDto {
    average: Option<f64>,
    count: i32,
}

#[derive(Deserialize)]
struct AniListDto {
    #[serde(default)]
    characters: Vec<CharacterDto>,
}

#[derive(Deserialize)]
struct CharacterDto {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    slug: String,
    number: String,
    title: Option<String>,
    published_at: Option<String>,
    views_count: i64,
}

impl ChapterDto {
    pub(crate) fn into_schapter(self, manga_slug: &str) -> Result<SChapter, SourceError> {
        let base_name = format!("الفصل {}", self.number);
        let name = match self.title {
            Some(title) if title != base_name => format!("{base_name} - {title}"),
            _ => base_name,
        };
        let parsed: f64 = self
            .number
            .parse()
            .map_err(|error| SourceError::Other(format!("invalid chapter number: {error}")))?;
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter::chapter_number is f32 matching upstream"
        )]
        let chapter_number = parsed as f32;
        let date_upload = self
            .published_at
            .as_deref()
            .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
            .map_or(0, |dt| dt.timestamp_millis());
        let mut memo = Map::new();
        memo.insert(MANGA_SLUG.to_owned(), Value::String(manga_slug.to_owned()));
        Ok(SChapter {
            url: self.slug,
            name,
            chapter_number,
            number: Some(chapter_number_string(parsed)),
            date_upload,
            stats: ChapterStats {
                views: Some(self.views_count),
                likes: None,
            },
            memo,
            ..SChapter::default()
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct ReaderDto {
    #[serde(rename = "chapterId")]
    pub(crate) chapter_id: String,
    #[serde(rename = "initialState")]
    pub(crate) state: StateDto,
    #[serde(rename = "initialAccess")]
    access: Option<AccessDto>,
}

impl ReaderDto {
    pub(crate) fn images(&self) -> Vec<String> {
        self.access
            .as_ref()
            .map_or_default(|access| access.pages.iter().map(|page| page.url.clone()).collect())
    }
}

#[derive(Deserialize)]
pub(crate) struct StateDto {
    status: String,
}

impl StateDto {
    pub(crate) fn is_idle(&self) -> bool {
        self.status == "cold" || self.status == "failed"
    }

    pub(crate) fn is_working(&self) -> bool {
        self.status == "processing" || self.status == "partial_ready"
    }
}

#[derive(Deserialize)]
struct AccessDto {
    pages: Vec<PageDto>,
}

#[derive(Deserialize)]
struct PageDto {
    url: String,
}

fn map_status(status: &str) -> i32 {
    match status {
        "ongoing" => STATUS_ONGOING,
        "completed" => STATUS_COMPLETED,
        "hiatus" => STATUS_ON_HIATUS,
        "cancelled" => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    }
}

fn map_age_rating(age: Option<i32>) -> Option<ContentRating> {
    match age {
        Some(12) => Some(ContentRating::Teen),
        Some(15) => Some(ContentRating::Mature),
        Some(18) => Some(ContentRating::Adults),
        _ => None,
    }
}
