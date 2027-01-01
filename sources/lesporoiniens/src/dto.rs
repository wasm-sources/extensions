use ext_common::api::{
    ChapterStats, ContentAccess, ExtraInfo, MangaStats, MangasPage, ReadingMode, SChapter, SManga,
    UpdateStrategy,
};
use ext_common::markdown::escape_markdown;
use ext_common::metadata::{chapter_number_string, rating_from_scale};
use serde::Deserialize;
use serde_json::{Map, Value};

pub(crate) const MEMO_SLUG: &str = "slug";
pub(crate) const MEMO_ID: &str = "id";

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;
const STATUS_DROPPED: i32 = 7;
const STATUS_UPCOMING: i32 = 8;

pub(crate) fn stored_url(slug: &str) -> String {
    format!("/{}", slug.replace('_', "-"))
}

fn slug_memo(slug: &str) -> Map<String, Value> {
    let mut memo = Map::new();
    memo.insert(MEMO_SLUG.to_owned(), Value::String(slug.to_owned()));
    memo
}

fn capitalize_first(input: &str) -> String {
    let mut chars = input.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::with_capacity(input.len());
    out.extend(first.to_uppercase());
    out.push_str(chars.as_str());
    out
}

fn parse_instant(raw: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|instant| instant.timestamp_millis())
}

#[derive(Deserialize)]
pub(crate) struct WorksDto {
    items: Vec<WorkDto>,
    total: i64,
    page: i64,
    limit: i64,
}

impl WorksDto {
    pub(crate) fn into_mangas_page(self) -> MangasPage {
        let has_next_page = self.page.saturating_mul(self.limit) < self.total;
        MangasPage {
            mangas: self.items.into_iter().map(WorkDto::into_smanga).collect(),
            has_next_page,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkDto {
    slug: String,
    title: String,
    cover_url: Option<String>,
}

impl WorkDto {
    pub(crate) fn into_smanga(self) -> SManga {
        SManga {
            url: stored_url(&self.slug),
            title: Some(self.title),
            thumbnail_url: self.cover_url,
            memo: slug_memo(&self.slug),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DetailsDto {
    slug: String,
    title: String,
    alt_titles: Option<Vec<String>>,
    cover_url: Option<String>,
    category: String,
    status: String,
    release_date: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    description: Option<String>,
    tags: Vec<String>,
    default_reading_mode: Option<String>,
    rating: RatingDto,
    favorites: FavoritesDto,
}

impl DetailsDto {
    pub(crate) fn into_smanga(self) -> SManga {
        let status = match self.status.as_str() {
            "en_cours" => STATUS_ONGOING,
            "termine" => STATUS_COMPLETED,
            "abandonne" => STATUS_DROPPED,
            "en_pause" => STATUS_ON_HIATUS,
            "a_venir" => STATUS_UPCOMING,
            _ => STATUS_UNKNOWN,
        };
        let rating = self
            .rating
            .average
            .and_then(|avg| rating_from_scale(avg, 5.0, Some(self.rating.count)));
        let description = self
            .description
            .filter(|text| !text.contains("Pas de synopsis"))
            .map(|text| escape_markdown(&text))
            .filter(|text| !text.trim().is_empty());
        let mut genres = Vec::with_capacity(self.tags.len() + 1);
        let category = capitalize_first(&self.category);
        if !category.is_empty() {
            genres.push(category);
        }
        genres.extend(self.tags);
        let genre = if genres.is_empty() {
            None
        } else {
            Some(genres.join(", "))
        };
        let mut extra_info = Vec::new();
        if let Some(year) = self
            .release_date
            .as_deref()
            .map(|date| date.chars().take(4).collect::<String>())
            .filter(|year| !year.is_empty())
        {
            extra_info.push(ExtraInfo {
                label: "Parution".to_owned(),
                value: year,
            });
        }
        let reading_mode = if self.default_reading_mode.as_deref() == Some("webtoon") {
            Some(ReadingMode::LongStrip)
        } else {
            None
        };
        SManga {
            url: stored_url(&self.slug),
            title: Some(self.title),
            alt_titles: self.alt_titles.unwrap_or_default(),
            thumbnail_url: self.cover_url,
            artist: self.artist.map(|value| value.trim().to_owned()),
            author: self.author.map(|value| value.trim().to_owned()),
            description,
            genre,
            status,
            rating,
            extra_info,
            stats: MangaStats {
                followers: Some(self.favorites.count),
                ..MangaStats::default()
            },
            reading_mode,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: slug_memo(&self.slug),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct RatingDto {
    average: Option<f64>,
    count: i32,
}

#[derive(Deserialize)]
pub(crate) struct FavoritesDto {
    count: i64,
}

#[derive(Deserialize)]
pub(crate) struct ChaptersDto {
    groups: Vec<VolumeDto>,
}

impl ChaptersDto {
    pub(crate) fn into_schapters(self, slug: &str) -> Vec<SChapter> {
        self.groups
            .into_iter()
            .flat_map(|group| group.into_schapters(slug))
            .collect()
    }
}

#[derive(Deserialize)]
pub(crate) struct VolumeDto {
    volume: Option<String>,
    chapters: Vec<ChapterDto>,
}

impl VolumeDto {
    fn into_schapters(self, slug: &str) -> Vec<SChapter> {
        let volume = self.volume.as_deref();
        self.chapters
            .into_iter()
            .map(|chapter| chapter.into_schapter(slug, volume))
            .collect()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    id: String,
    number: Option<String>,
    label: Option<String>,
    title: String,
    published_at: Option<String>,
    locked: bool,
    vip_until: Option<String>,
    views: i64,
    teams: Vec<TeamDto>,
}

impl ChapterDto {
    fn into_schapter(self, slug: &str, volume: Option<&str>) -> SChapter {
        let url_tail = self.number.as_deref().unwrap_or(&self.id);
        let url = format!("{}/{url_tail}", stored_url(slug));
        let mut name = String::new();
        if let Some(vol) = volume {
            name.push_str("Vol. ");
            name.push_str(vol);
            name.push(' ');
        }
        if let Some(label) = self.label.as_deref() {
            name.push_str(label);
        } else if let Some(number) = self.number.as_deref() {
            name.push_str("Ch. ");
            name.push_str(number);
        } else {
            name.push_str("Chapitre spécial");
        }
        if !self.title.is_empty() {
            name.push_str(" - ");
            name.push_str(&self.title);
        }
        let chapter_number = self
            .number
            .as_deref()
            .and_then(|value| value.parse::<f32>().ok())
            .unwrap_or(-1.0);
        let number = self
            .number
            .as_deref()
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite())
            .map(chapter_number_string);
        let scanlators: Vec<String> = self.teams.into_iter().map(|team| team.name).collect();
        let scanlator = if scanlators.is_empty() {
            None
        } else {
            Some(scanlators.join(", "))
        };
        let date_upload = self
            .published_at
            .as_deref()
            .and_then(parse_instant)
            .unwrap_or(0);
        let content_access = if !self.locked {
            ContentAccess::Open
        } else if let Some(unlock_at_ms) = self.vip_until.as_deref().and_then(parse_instant) {
            ContentAccess::Scheduled { unlock_at_ms }
        } else {
            ContentAccess::Locked
        };
        let mut memo = slug_memo(slug);
        memo.insert(MEMO_ID.to_owned(), Value::String(self.id));
        SChapter {
            url,
            name,
            volume: volume
                .and_then(|value| value.parse::<i32>().ok())
                .map(|value| value.to_string()),
            chapter_number,
            number,
            scanlator,
            scanlators,
            date_upload,
            content_access,
            stats: ChapterStats {
                views: Some(self.views),
                ..ChapterStats::default()
            },
            memo,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct TeamDto {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct PagesDto {
    pub(crate) pages: Vec<String>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct TagDto {
    pub(crate) name: String,
}
