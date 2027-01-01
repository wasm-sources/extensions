use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{MangasPage, Page, SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::{Map, Value};

const JAKARTA_OFFSET_SECONDS: i32 = 7 * 3600;
const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 86_400_000;
const MONTHS: [(&str, u32); 16] = [
    ("jan", 1),
    ("feb", 2),
    ("mar", 3),
    ("apr", 4),
    ("mei", 5),
    ("may", 5),
    ("jun", 6),
    ("jul", 7),
    ("agu", 8),
    ("aug", 8),
    ("sep", 9),
    ("okt", 10),
    ("oct", 10),
    ("nov", 11),
    ("des", 12),
    ("dec", 12),
];

#[derive(Deserialize)]
pub(crate) struct ComicListResponse {
    items: Option<Vec<ComicDto>>,
    page: Option<i64>,
    #[serde(rename = "totalPages")]
    total_pages: Option<i64>,
}

impl ComicListResponse {
    #[must_use]
    pub(crate) fn into_page(self) -> MangasPage {
        let has_next_page = self.page.unwrap_or(0) < self.total_pages.unwrap_or(0);
        MangasPage {
            mangas: self
                .items
                .unwrap_or_default()
                .iter()
                .map(ComicDto::to_smanga)
                .collect(),
            has_next_page,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ComicDto {
    pub id: i64,
    pub slug: String,
    pub title: String,
    pub genres: Option<Vec<String>>,
    pub comic_status: Option<String>,
    pub author: Option<String>,
    pub artist: Option<String>,
    pub synopsis: Option<String>,
    pub cover_url: Option<String>,
}

impl ComicDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        let author = [self.author.as_deref(), self.artist.as_deref()]
            .into_iter()
            .flatten()
            .filter(|value| !value.trim().is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let genres = self.genres.clone().unwrap_or_default();
        let mut memo = Map::new();
        memo.insert("id".to_owned(), Value::from(self.id));
        SManga {
            url: format!("/manga/{}", self.slug),
            title: Some(self.title.clone()),
            artist: None,
            author: Some(author),
            description: self.synopsis.clone(),
            genre: (!genres.is_empty()).then(|| genres.join(", ")),
            status: status(self.comic_status.as_deref()),
            thumbnail_url: self.cover_url.clone(),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo,
            ..Default::default()
        }
    }
}

fn status(code: Option<&str>) -> i32 {
    match code.map(str::to_lowercase).as_deref() {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("hiatus") => 6,
        Some("cancelled" | "canceled") => 5,
        _ => 0,
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    id: i64,
    n: Option<f32>,
    title: Option<String>,
    #[serde(rename = "releasedLabel")]
    released_label: Option<String>,
}

impl ChapterDto {
    #[must_use]
    pub(crate) fn to_schapter(&self, comic_id: i64, slug: &str, now: i64) -> SChapter {
        let number = self.n.map(|value| value.to_string());
        let mut memo = Map::new();
        if let Some(number) = &number {
            memo.insert(
                "path".to_owned(),
                Value::String(format!("/read/id/{slug}/ch{number}-{}", self.id)),
            );
        }
        SChapter {
            url: format!("/{comic_id}/{}", self.id),
            name: self
                .title
                .clone()
                .unwrap_or_else(|| format!("Chapter {}", number.as_deref().unwrap_or("null"))),
            date_upload: parse_relative_label(self.released_label.as_deref(), now),
            chapter_number: self.n.unwrap_or(0.0),
            scanlator: None,
            memo,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDetailDto {
    pages: Option<Vec<PageDto>>,
}

impl ChapterDetailDto {
    #[must_use]
    pub(crate) fn into_pages(self) -> Vec<Page> {
        self.pages
            .unwrap_or_default()
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.url),
                music_key: None,
            })
            .collect()
    }
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    url: String,
}

fn parse_relative_label(label: Option<&str>, now: i64) -> i64 {
    let Some(label) = label.filter(|label| !label.trim().is_empty()) else {
        return 0;
    };
    let digits = || -> i64 {
        label
            .chars()
            .filter(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .unwrap_or(0)
    };
    if label.contains("baru saja") {
        return now;
    }
    if label.contains("menit") {
        return now - digits() * MINUTE_MS;
    }
    if label.contains("jam") {
        return now - digits() * HOUR_MS;
    }
    if label.contains("hari") {
        return now - digits() * DAY_MS;
    }
    parse_absolute_label(label)
}

fn parse_absolute_label(label: &str) -> i64 {
    let parts: Vec<&str> = label.split(' ').collect();
    let &[day, month, year] = parts.as_slice() else {
        return 0;
    };
    let Ok(day) = day.parse::<u32>() else {
        return 0;
    };
    let Ok(year) = year.parse::<i32>() else {
        return 0;
    };
    let month_lower = month.to_lowercase();
    let Some((_, month)) = MONTHS.iter().find(|(name, _)| *name == month_lower) else {
        return 0;
    };
    let Some(date) = NaiveDate::from_ymd_opt(year, *month, day) else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(JAKARTA_OFFSET_SECONDS) else {
        return 0;
    };
    zone.from_local_datetime(&midnight)
        .single()
        .map_or(0, |instant| instant.timestamp_millis())
}
