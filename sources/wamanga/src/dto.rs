use ext_common::api::{Page, SChapter, SManga};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::date::instant_millis;

const NOT_AVAILABLE: &str = "N/A";

const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;
const STATUS_UNKNOWN: i32 = 0;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Catalog {
    #[serde(default)]
    pub initial_mangas: Vec<ListItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListItem {
    slug: String,
    title: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    cover_url: Option<String>,
}

impl ListItem {
    pub(crate) fn to_smanga(&self, base_url: &str) -> SManga {
        SManga {
            url: format!("{}/{}", self.kind, self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: absolute_url(self.cover_url.as_deref(), base_url),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Details {
    pub manga: MangaDetails,
    #[serde(default)]
    pub same_mangas: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDetails {
    slug: String,
    title: String,
    #[serde(default)]
    title_english: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    year: Option<i64>,
    #[serde(default)]
    cover_url: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    alternate_titles: Vec<String>,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default)]
    authors: Option<Vec<String>>,
    #[serde(default)]
    artists: Option<Vec<String>>,
    #[serde(default)]
    status_title: Option<String>,
    #[serde(default)]
    pegi_rating: Option<String>,
    #[serde(default)]
    likes: Option<i64>,
    #[serde(default)]
    views: Option<i64>,
    #[serde(default)]
    pub chapters: Vec<Chapter>,
}

impl MangaDetails {
    pub(crate) fn manga_url(&self) -> String {
        format!("{}/{}", self.kind, self.slug)
    }

    pub(crate) fn to_smanga(&self, base_url: &str) -> SManga {
        let mut extra_info = Vec::new();
        if let Some(year) = self.year {
            extra_info.push(ext_common::api::ExtraInfo {
                label: "Год выпуска".to_owned(),
                value: year.to_string(),
            });
        }
        if let Some(rating) = self
            .pegi_rating
            .as_deref()
            .filter(|rating| !rating.trim().is_empty())
        {
            extra_info.push(ext_common::api::ExtraInfo {
                label: "Возрастное ограничение".to_owned(),
                value: rating.to_owned(),
            });
        }
        let alt_titles: Vec<String> = self
            .alternate_titles
            .iter()
            .map(String::as_str)
            .chain(self.title_english.as_deref())
            .filter(|title| title.trim() != self.slug)
            .map(str::to_owned)
            .collect();
        SManga {
            url: self.manga_url(),
            title: Some(self.title.clone()),
            thumbnail_url: absolute_url(self.cover_url.as_deref(), base_url),
            author: credit_list(self.authors.as_deref()),
            artist: credit_list(self.artists.as_deref()),
            genre: Some(self.genres.join(", ")),
            status: status_of(self.status_title.as_deref()),
            description: Some(self.build_description()),
            alt_titles,
            stats: ext_common::api::MangaStats {
                views: self.views,
                likes: self.likes,
                ..Default::default()
            },
            extra_info,
            initialized: true,
            ..SManga::default()
        }
    }

    fn build_description(&self) -> String {
        let mut out = String::new();
        if let Some(description) = self.description.as_deref()
            && !description.trim().is_empty()
        {
            out.push_str(description.trim());
        }
        let mut stats = Vec::new();
        if let Some(views) = self.views {
            stats.push(format!("Просмотров: {}", format_count(views)));
        }
        if let Some(likes) = self.likes {
            stats.push(format!("Лайков: {}", format_count(likes)));
        }
        if let Some(year) = self.year {
            stats.push(format!("Год выпуска: {year}"));
        }
        if let Some(rating) = self.pegi_rating.as_deref()
            && !rating.trim().is_empty()
        {
            stats.push(format!("Возрастное ограничение: {rating}"));
        }
        if !stats.is_empty() {
            out.push_str("\n\n");
            out.push_str(&stats.join("\n"));
        }
        let alternates = self.clean_alternate_titles();
        if !alternates.is_empty() {
            out.push_str("\n\nАльтернативные названия:");
            for title in &alternates {
                out.push_str("\n• ");
                out.push_str(title);
            }
        }
        out.trim().to_owned()
    }

    fn clean_alternate_titles(&self) -> Vec<String> {
        let excluded = [self.slug.as_str(), self.title.trim()];
        let mut titles: Vec<String> = Vec::new();
        for title in self
            .alternate_titles
            .iter()
            .map(String::as_str)
            .chain(self.title_english.as_deref())
            .map(str::trim)
            .filter(|title| !title.is_empty() && !excluded.contains(title))
        {
            if !titles.iter().any(|seen| seen == title) {
                titles.push(title.to_owned());
            }
        }
        titles
    }
}

fn status_of(status_title: Option<&str>) -> i32 {
    match status_title.map(str::to_lowercase).as_deref() {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        Some("paused" | "on hiatus" | "hiatus") => STATUS_ON_HIATUS,
        Some("discontinued" | "cancelled") => STATUS_CANCELLED,
        Some("abandoned") => 7,
        _ => STATUS_UNKNOWN,
    }
}

fn format_count(count: i64) -> String {
    if count >= 1_000_000 {
        let millions = count / 1_000_000;
        let tenths = (count % 1_000_000) / 100_000;
        if tenths == 0 {
            format!("{millions}M")
        } else {
            format!("{millions}.{tenths}M")
        }
    } else if count >= 1_000 {
        let thousands = count / 1_000;
        let tenths = (count % 1_000) / 100;
        if tenths == 0 {
            format!("{thousands}K")
        } else {
            format!("{thousands}.{tenths}K")
        }
    } else {
        count.to_string()
    }
}

pub(crate) fn absolute_url(value: Option<&str>, base_url: &str) -> Option<String> {
    value
        .filter(|value| !value.trim().is_empty())
        .map(|value| format!("{base_url}/{}", value.trim_start_matches('/')))
}

fn credit_list(values: Option<&[String]>) -> Option<String> {
    values
        .map(|items| {
            items
                .iter()
                .filter(|item| item.as_str() != NOT_AVAILABLE)
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|joined| !joined.is_empty())
}

#[derive(Deserialize, serde::Serialize)]
pub(crate) struct RelatedManga {
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub thumbnail: Option<String>,
}

impl RelatedManga {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.url.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.thumbnail.clone(),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chapter {
    position: Value,
    #[serde(default)]
    created_at: Option<String>,
}

impl Chapter {
    pub(crate) fn position(&self) -> String {
        primitive_text(&self.position).unwrap_or_default()
    }

    pub(crate) fn to_schapter(&self, manga_url: &str) -> SChapter {
        let position = self.position();
        SChapter {
            url: format!("{manga_url}/{position}"),
            name: format!("Глава {position}"),
            chapter_number: position.parse::<f32>().unwrap_or(-1.0),
            number: position
                .parse::<f64>()
                .ok()
                .map(ext_common::metadata::chapter_number_string),
            date_upload: instant_millis(self.created_at.as_deref()),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Pages {
    pub chapter: ChapterPages,
}

#[derive(Deserialize)]
pub(crate) struct ChapterPages {
    pub files: Vec<FileEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FileEntry {
    disk_file: String,
    position: Value,
}

impl FileEntry {
    pub(crate) fn order(&self) -> f64 {
        primitive_text(&self.position)
            .and_then(|text| text.parse::<f64>().ok())
            .unwrap_or(0.0)
    }

    pub(crate) fn to_page(&self, index: i32, base_url: &str) -> Page {
        Page {
            index,
            url: String::new(),
            image_url: Some(format!("{base_url}{}", self.disk_file)),
            music_key: None,
        }
    }
}

fn primitive_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

pub(crate) fn related_memo(related: &[SManga]) -> Map<String, Value> {
    let mut memo = Map::new();
    let list: Vec<RelatedManga> = related
        .iter()
        .map(|manga| RelatedManga {
            url: manga.url.clone(),
            title: manga.title.clone().unwrap_or_default(),
            thumbnail: manga.thumbnail_url.clone(),
        })
        .collect();
    if let Ok(value) = serde_json::to_value(&list) {
        memo.insert("related".to_owned(), value);
    }
    memo
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn details(value: Value) -> MangaDetails {
        serde_json::from_value(value).expect("details")
    }

    #[test]
    fn abbreviates_counts_like_the_original() {
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_400), "1.4K");
        assert_eq!(format_count(65_648), "65.6K");
        assert_eq!(format_count(1_424_015), "1.4M");
        assert_eq!(format_count(2_000_000), "2M");
    }

    #[test]
    fn builds_the_description_from_stats_and_alternate_titles() {
        let manga = details(json!({
            "slug": "slug",
            "title": "Title",
            "titleEnglish": "English",
            "type": "manga",
            "year": 2024,
            "description": "  body  ",
            "alternateTitles": ["slug", " Title ", "Alt"],
            "genres": ["A", "B"],
            "likes": 65_648,
            "views": 1_424_015,
            "pegiRating": "18+",
            "chapters": [],
        }));
        assert_eq!(
            manga.build_description(),
            "body\n\nПросмотров: 1.4M\nЛайков: 65.6K\nГод выпуска: 2024\nВозрастное ограничение: 18+\n\nАльтернативные названия:\n• Alt\n• English"
        );
        assert_eq!(manga.to_smanga("https://x").genre.as_deref(), Some("A, B"));
    }

    #[test]
    fn maps_status_titles() {
        assert_eq!(status_of(Some("Ongoing")), STATUS_ONGOING);
        assert_eq!(status_of(Some("Completed")), STATUS_COMPLETED);
        assert_eq!(status_of(Some("On Hiatus")), STATUS_ON_HIATUS);
        assert_eq!(status_of(Some("Cancelled")), STATUS_CANCELLED);
        assert_eq!(status_of(Some("unknown")), STATUS_UNKNOWN);
        assert_eq!(status_of(None), STATUS_UNKNOWN);
    }

    #[test]
    fn joins_credits_and_drops_placeholders() {
        let credits = vec!["N/A".to_owned(), "Ada".to_owned(), "Bob".to_owned()];
        assert_eq!(credit_list(Some(&credits)).as_deref(), Some("Ada, Bob"));
        let empty = vec!["N/A".to_owned()];
        assert_eq!(credit_list(Some(&empty)), None);
        assert_eq!(credit_list(None), None);
    }

    #[test]
    fn builds_chapter_urls_from_the_details_manga_url() {
        let chapter: Chapter = serde_json::from_value(json!({
            "position": "12.5",
            "createdAt": "2026-12-04T13:52:38.931Z",
        }))
        .expect("chapter");
        let built = chapter.to_schapter("manhwa/slug");
        assert_eq!(built.url, "manhwa/slug/12.5");
        assert_eq!(built.name, "Глава 12.5");
        assert!((built.chapter_number - 12.5).abs() < f32::EPSILON);
        assert_eq!(built.date_upload, 1_796_392_358_931);
    }

    #[test]
    fn sorts_files_by_position_like_the_original() {
        let file: FileEntry = serde_json::from_value(json!({
            "diskFile": "/a/1.webp",
            "position": "1.000000000",
        }))
        .expect("file");
        assert!((file.order() - 1.0).abs() < f64::EPSILON);
        let page = file.to_page(3, "https://wamanga.ru");
        assert_eq!(page.index, 3);
        assert_eq!(
            page.image_url.as_deref(),
            Some("https://wamanga.ru/a/1.webp")
        );
    }
}
