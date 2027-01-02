use std::collections::BTreeMap;
use std::sync::LazyLock;

use chrono::DateTime;
use ext_common::api::{
    ChapterStats, ContentRating, MangaRating, MangaStats, MangaTracker, MangasPage, Page,
    ReadingMode, SChapter, SManga, STATUS_CANCELLED, STATUS_COMPLETED, STATUS_ON_HIATUS,
    STATUS_ONGOING, STATUS_UNKNOWN, UpdateStrategy,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value};

pub(crate) const MANGA_ID: &str = "mangaId";
const IMAGE_URL: &str = "https://cdn3.alterkaiscans.my.id/komikdex-uploads";
const MATURE_GENRES: &[&str] = &[
    "Ecchi", "Adult", "Mature", "Smut", "Hentai", "Erotica", "NSFW",
];

static NUMBER_ONLY_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:ch(?:apter|\.)?\s*)?[\d.]+$").ok());

#[derive(Deserialize)]
pub(crate) struct DataDto<T> {
    pub(crate) data: T,
}

#[derive(Deserialize)]
pub(crate) struct NameDto {
    pub(crate) name: String,
}

#[derive(Deserialize)]
pub(crate) struct RankedMangaDto {
    pub(crate) manga: MangaDto,
}

#[derive(Deserialize)]
pub(crate) struct MangaListDto {
    data: Vec<MangaDto>,
    meta: MetaDto,
}

impl MangaListDto {
    pub(crate) fn to_mangas_page(&self) -> MangasPage {
        MangasPage {
            mangas: self.data.iter().map(|item| item.to_smanga(false)).collect(),
            has_next_page: self.meta.page < self.meta.total_pages,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MetaDto {
    page: i32,
    total_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct CountDto {
    views: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDto {
    id: String,
    title: String,
    alternative_titles: Vec<String>,
    description: Option<String>,
    genres: Vec<String>,
    status: String,
    covers: Vec<String>,
    score: f64,
    rating_count: i32,
    mal_id: Option<i32>,
    anilist_id: Option<i32>,
    author: Option<NameDto>,
    chapters: Option<Vec<ChapterDto>>,
    #[serde(rename = "_count")]
    count: Option<CountDto>,
}

impl MangaDto {
    pub(crate) fn to_smanga(&self, initialized: bool) -> SManga {
        let thumbnail_url = self
            .covers
            .first()
            .map(|cover| format!("{IMAGE_URL}/{cover}"));
        let description = self.description.as_deref().and_then(|text| {
            let mut builder = MarkdownDescription::default();
            builder.description_text(text);
            builder.build()
        });
        let original_language = self
            .genres
            .iter()
            .find_map(|genre| comic_type_language(genre))
            .map(str::to_owned);
        let content_rating = self
            .genres
            .iter()
            .any(|genre| MATURE_GENRES.contains(&genre.as_str()))
            .then_some(ContentRating::Mature);
        let mut trackers = BTreeMap::new();
        if let Some(id) = self.anilist_id {
            trackers.insert(MangaTracker::AniList, id.to_string());
        }
        if let Some(id) = self.mal_id {
            trackers.insert(MangaTracker::MyAnimeList, id.to_string());
        }
        let reading_mode = self
            .genres
            .iter()
            .any(|genre| genre == "Vertical")
            .then_some(ReadingMode::LongStrip);
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url,
            artist: None,
            author: self.author.as_ref().map(|author| author.name.clone()),
            description,
            genre: None,
            status: map_status(&self.status),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized,
            memo: Map::new(),
            alt_titles: self
                .alternative_titles
                .iter()
                .map(|item| item.trim())
                .filter(|item| !item.is_empty() && !item.eq_ignore_ascii_case(self.title.trim()))
                .map(str::to_owned)
                .collect(),
            original_language,
            content_rating,
            rating: rating_of(self.score, self.rating_count),
            genres: self.genres.clone(),
            trackers,
            stats: MangaStats {
                views: self.count.as_ref().and_then(|count| count.views),
                likes: None,
                followers: None,
            },
            reading_mode,
            ..Default::default()
        }
    }

    pub(crate) fn to_schapter_list(&self) -> Vec<SChapter> {
        let mut chapters: Vec<&ChapterDto> = self
            .chapters
            .as_deref()
            .unwrap_or_default()
            .iter()
            .collect();
        chapters.sort_by(|left, right| right.number.total_cmp(&left.number));
        chapters
            .into_iter()
            .map(|chapter| chapter.to_schapter(&self.id))
            .collect()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    id: String,
    title: String,
    number: f64,
    group: NameDto,
    created_at: String,
    #[serde(rename = "_count")]
    count: CountDto,
}

impl ChapterDto {
    fn to_schapter(&self, manga_id: &str) -> SChapter {
        let number_str = chapter_number_string(self.number);
        let name = if is_number_only(&self.title) {
            self.title.clone()
        } else {
            format!("Ch. {number_str}: {}", self.title)
        };
        let mut memo = Map::new();
        memo.insert(MANGA_ID.to_owned(), Value::String(manga_id.to_owned()));
        let date_upload =
            DateTime::parse_from_rfc3339(&self.created_at).map_or(0, |dt| dt.timestamp_millis());
        SChapter {
            url: self.id.clone(),
            name,
            chapter_number: f64_to_f32(self.number),
            scanlator: None,
            date_upload,
            memo,
            number: Some(number_str),
            scanlators: vec![self.group.name.clone()],
            stats: ChapterStats {
                views: self.count.views,
                likes: None,
            },
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct PagesDto {
    images: Vec<String>,
}

impl PagesDto {
    pub(crate) fn to_page_list(&self) -> Vec<Page> {
        self.images
            .iter()
            .enumerate()
            .map(|(index, path)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{IMAGE_URL}/{path}")),
                music_key: None,
            })
            .collect()
    }
}

fn map_status(status: &str) -> i32 {
    match status {
        "ONGOING" => STATUS_ONGOING,
        "COMPLETED" => STATUS_COMPLETED,
        "HIATUS" => STATUS_ON_HIATUS,
        "CANCELLED" => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    }
}

fn rating_of(score: f64, votes: i32) -> Option<MangaRating> {
    if !score.is_finite() || score <= 0.0 {
        return None;
    }
    rating_from_scale(score, 10.0, Some(votes))
}

fn is_number_only(title: &str) -> bool {
    NUMBER_ONLY_REGEX
        .as_ref()
        .is_some_and(|regex| regex.is_match(title))
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "Source API represents chapter_number as f32"
)]
const fn f64_to_f32(value: f64) -> f32 {
    value as f32
}
