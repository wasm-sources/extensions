use std::collections::BTreeMap;

use chrono::DateTime;
use ext_common::api::{
    ChapterStats, ContentRating, ExternalLink, ExtraInfo, MangaTracker, Page, SChapter, SManga,
    STATUS_CANCELLED, STATUS_COMPLETED, STATUS_ON_HIATUS, STATUS_ONGOING, STATUS_UNKNOWN,
    UpdateStrategy,
};
use ext_common::markdown::escape_markdown;
use ext_common::metadata::chapter_number_string;
use serde::Deserialize;
use serde_json::{Map, Value};

#[derive(Deserialize)]
pub(crate) struct CatalogResponse {
    pub(crate) items: Vec<CatalogManga>,
    pub(crate) total: i32,
}

#[derive(Deserialize)]
pub(crate) struct CatalogManga {
    slug: String,
    name: String,
    cover: String,
}

impl CatalogManga {
    pub(crate) fn into_smanga(self) -> SManga {
        SManga {
            url: self.slug,
            title: Some(self.name),
            thumbnail_url: Some(self.cover),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct FullManga {
    slug: String,
    name: String,
    cover: String,
    name_en: Option<String>,
    aliases: Option<Vec<String>>,
    description: String,
    #[serde(rename = "type")]
    kind: String,
    status: String,
    content_rating: String,
    year: i32,
    genres: Vec<ElementDto>,
    tags: Vec<ElementDto>,
    trackers: Vec<TrackerDto>,
}

#[derive(Deserialize)]
struct TrackerDto {
    code: String,
    external_id: String,
    name: String,
    url: String,
    score: f64,
}

#[derive(Deserialize)]
struct ElementDto {
    name_uk: String,
}

impl FullManga {
    pub(crate) fn into_smanga(self) -> SManga {
        let mut alt_titles = Vec::new();
        if let Some(name_en) = self.name_en {
            alt_titles.push(name_en);
        }
        if let Some(aliases) = self.aliases {
            alt_titles.extend(aliases);
        }
        let genres = self
            .genres
            .into_iter()
            .chain(self.tags)
            .map(|element| element.name_uk)
            .collect();
        let status = match self.status.as_str() {
            "ongoing" => STATUS_ONGOING,
            "completed" => STATUS_COMPLETED,
            "hiatus" => STATUS_ON_HIATUS,
            "cancelled" => STATUS_CANCELLED,
            _ => STATUS_UNKNOWN,
        };
        let original_language = match self.kind.as_str() {
            "manga" => Some("ja".to_owned()),
            "manhwa" => Some("ko".to_owned()),
            "manhua" => Some("zh".to_owned()),
            "oel" => Some("en".to_owned()),
            _ => None,
        };
        let content_rating = match self.content_rating.as_str() {
            "safe" => Some(ContentRating::Everyone),
            "suggestive" => Some(ContentRating::Teen),
            "erotica" => Some(ContentRating::Mature),
            "pornographic" => Some(ContentRating::Adults),
            _ => None,
        };
        let external_links = self
            .trackers
            .iter()
            .map(|tracker| ExternalLink {
                label: if tracker.score > 0.0 {
                    format!("[{:.1}] {}", tracker.score, tracker.name)
                } else {
                    tracker.name.clone()
                },
                url: tracker.url.clone(),
                language: None,
            })
            .collect();
        let trackers = collect_trackers(&self.trackers);
        SManga {
            url: self.slug,
            title: Some(self.name),
            thumbnail_url: Some(self.cover),
            description: Some(escape_markdown(&self.description)),
            status,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            alt_titles,
            original_language,
            content_rating,
            genres,
            external_links,
            extra_info: vec![ExtraInfo {
                label: "Рік випуску".to_owned(),
                value: self.year.to_string(),
            }],
            trackers,
            ..SManga::default()
        }
    }
}

fn find_tracker<'a>(trackers: &'a [TrackerDto], code: &str) -> Option<&'a str> {
    trackers
        .iter()
        .find(|tracker| tracker.code == code)
        .map(|tracker| tracker.external_id.as_str())
}

fn collect_trackers(trackers: &[TrackerDto]) -> BTreeMap<MangaTracker, String> {
    let mut map = BTreeMap::new();
    let direct = [
        ("anilist", MangaTracker::AniList),
        ("anime_planet", MangaTracker::AnimePlanet),
        ("hikka", MangaTracker::Hikka),
        ("kitsu", MangaTracker::Kitsu),
        ("mangabaka", MangaTracker::MangaBaka),
        ("mal", MangaTracker::MyAnimeList),
    ];
    for (code, kind) in direct {
        if let Some(id) = find_tracker(trackers, code) {
            map.insert(kind, id.to_owned());
        }
    }
    if let Some(id) =
        find_tracker(trackers, "mangaupdates").and_then(|raw| i64::from_str_radix(raw, 36).ok())
    {
        map.insert(MangaTracker::MangaUpdates, id.to_string());
    }
    map
}

#[derive(Deserialize)]
pub(crate) struct ChaptersResponse {
    pub(crate) items: Vec<ChapterDto>,
    pub(crate) pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    number: f64,
    name: String,
    created_at: String,
    views: i32,
}

impl ChapterDto {
    pub(crate) fn into_schapter(self, slug: &str) -> SChapter {
        let number_str = chapter_number_string(self.number);
        let date_upload = DateTime::parse_from_rfc3339(&self.created_at)
            .ok()
            .map_or(0, |dt| dt.timestamp_millis());
        let mut memo = Map::new();
        memo.insert("slug".to_owned(), Value::String(slug.to_owned()));
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter chapter_number is f32"
        )]
        let chapter_number = self.number as f32;
        SChapter {
            url: number_str.clone(),
            name: self.name,
            chapter_number,
            date_upload,
            memo,
            number: Some(number_str),
            note: Some("Перекладено ШІ".to_owned()),
            stats: ChapterStats {
                views: Some(i64::from(self.views)),
                ..ChapterStats::default()
            },
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct PagesResponse {
    pub(crate) pages: Vec<PageDto>,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    pub(crate) index: i32,
    pub(crate) url: String,
}

impl PageDto {
    pub(crate) fn into_page(self) -> Page {
        Page {
            index: self.index,
            url: String::new(),
            image_url: Some(self.url),
            music_key: None,
        }
    }
}

#[derive(Clone, Deserialize)]
pub(crate) struct CatalogData {
    pub(crate) genres: Vec<CatalogElement>,
    pub(crate) tags: Vec<CatalogElement>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct CatalogElement {
    pub(crate) slug: String,
    #[serde(rename = "name_uk")]
    pub(crate) name: String,
}
