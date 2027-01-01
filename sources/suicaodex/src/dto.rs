use chrono::DateTime;
use ext_common::api::{Page, SChapter, SManga};
use serde::Deserialize;
use serde_json::{Map, Value};

const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const ON_HIATUS: i32 = 6;
const CANCELLED: i32 = 5;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListResponse<T> {
    pub data: Vec<T>,
    pub meta: Meta,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Meta {
    pub page: i32,
    #[serde(default)]
    total_pages: i32,
}

impl Meta {
    #[must_use]
    pub(crate) fn has_next(&self) -> bool {
        self.page < self.total_pages
    }

    #[must_use]
    pub(crate) fn total_pages(&self) -> i32 {
        self.total_pages
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Tag {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Person {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Cover {
    #[serde(default)]
    url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Manga {
    year: Option<i32>,
    #[serde(default)]
    alternative_titles: std::collections::BTreeMap<String, Vec<String>>,
    statistics: Option<Statistics>,
    #[serde(default)]
    groups: Vec<ChapterGroup>,
    original_language: Option<String>,
    content_rating: Option<String>,
    id: String,
    slug: String,
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    cover: Option<Cover>,
    #[serde(default)]
    tags: Vec<Tag>,
    #[serde(default)]
    authors: Vec<Person>,
    #[serde(default)]
    artists: Vec<Person>,
}

#[derive(Deserialize)]
struct Statistics {
    views: Option<i64>,
    follows: Option<i64>,
}
impl Manga {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover.as_ref().map(|cover| cover.url.clone()),
            alt_titles: self
                .alternative_titles
                .values()
                .flatten()
                .cloned()
                .collect(),
            genres: self.tags.iter().map(|t| t.name.clone()).collect(),
            original_language: self
                .original_language
                .clone()
                .filter(|v| !v.trim().is_empty() && v != "und"),
            content_rating: match self
                .content_rating
                .as_deref()
                .map(str::to_lowercase)
                .as_deref()
            {
                Some("safe") => Some(ext_common::api::ContentRating::Everyone),
                Some("suggestive") => Some(ext_common::api::ContentRating::Teen),
                Some("erotica") => Some(ext_common::api::ContentRating::Mature),
                Some("pornographic") => Some(ext_common::api::ContentRating::Adults),
                _ => None,
            },
            stats: ext_common::api::MangaStats {
                views: self.statistics.as_ref().and_then(|s| s.views),
                followers: self.statistics.as_ref().and_then(|s| s.follows),
                likes: None,
            },
            extra_info: {
                let mut groups = Vec::new();
                for group in &self.groups {
                    if !groups.contains(&group.name.as_str()) {
                        groups.push(group.name.as_str());
                    }
                }
                [
                    ("Năm phát hành", self.year.map(|y| y.to_string())),
                    ("Nhóm dịch", (!groups.is_empty()).then(|| groups.join(", "))),
                ]
                .into_iter()
                .filter_map(|(label, value)| {
                    Some(ext_common::api::ExtraInfo {
                        label: label.to_owned(),
                        value: value?,
                    })
                })
                .collect()
            },
            description: self.description.clone(),
            author: joined(&self.authors),
            artist: joined(&self.artists),
            genre: joined(&self.tags),
            status: parse_status(self.status.as_deref()),
            memo: self.memo(),
            ..SManga::default()
        }
    }

    #[must_use]
    pub(crate) fn to_list_smanga(&self) -> SManga {
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover.as_ref().map(|cover| cover.url.clone()),
            memo: self.memo(),
            ..SManga::default()
        }
    }

    fn memo(&self) -> Map<String, Value> {
        let mut memo = Map::new();
        memo.insert("slug".to_owned(), Value::from(self.slug.clone()));
        memo
    }
}

fn joined<T: Named>(items: &[T]) -> Option<String> {
    let names: Vec<&str> = items.iter().map(Named::name).collect();
    if names.is_empty() {
        None
    } else {
        Some(names.join(", "))
    }
}

trait Named {
    fn name(&self) -> &str;
}

impl Named for Person {
    fn name(&self) -> &str {
        &self.name
    }
}

impl Named for Tag {
    fn name(&self) -> &str {
        &self.name
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chapter {
    statistics: Option<Statistics>,
    id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    volume: Option<String>,
    #[serde(default)]
    number: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    groups: Vec<ChapterGroup>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterGroup {
    #[serde(default)]
    name: String,
}

impl Chapter {
    #[must_use]
    pub(crate) fn to_schapter(&self) -> SChapter {
        let mut name = String::new();
        if let Some(volume) = &self.volume {
            name.push_str("Vol. ");
            name.push_str(volume);
            name.push(' ');
        }
        if let Some(number) = &self.number {
            name.push_str("Ch. ");
            name.push_str(number);
        }
        if let Some(title) = self
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
        {
            if !name.is_empty() {
                name.push_str(" - ");
            }
            name.push_str(title);
        }
        if name.is_empty() {
            name.push_str("Chapter");
        }
        let groups: Vec<&str> = self
            .groups
            .iter()
            .map(|group| group.name.as_str())
            .collect();
        SChapter {
            url: self.id.clone(),
            name,
            number: self
                .number
                .as_deref()
                .and_then(|s| s.parse::<f64>().ok())
                .map(ext_common::metadata::chapter_number_string),
            volume: self.volume.clone(),
            scanlators: self.groups.iter().map(|g| g.name.clone()).collect(),
            stats: ext_common::api::ChapterStats {
                views: self.statistics.as_ref().and_then(|s| s.views),
                likes: None,
            },
            chapter_number: self
                .number
                .as_deref()
                .and_then(|number| number.parse::<f32>().ok())
                .unwrap_or(-1.0),
            date_upload: instant_millis(self.published_at.as_deref()),
            scanlator: (!groups.is_empty()).then(|| groups.join(", ")),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageRef {
    #[serde(default)]
    position: i32,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    replica_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDetail {
    #[serde(default)]
    pages: Vec<PageRef>,
}

impl ChapterDetail {
    #[must_use]
    pub(crate) fn into_pages(mut self) -> Vec<Page> {
        self.pages.sort_by_key(|page| page.position);
        self.pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: page.url.clone().or_else(|| page.replica_url.clone()),
                music_key: None,
            })
            .collect()
    }
}

#[must_use]
pub(crate) fn instant_millis(raw: Option<&str>) -> i64 {
    raw.and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |date| date.timestamp_millis())
}

#[must_use]
pub(crate) fn parse_status(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing") => ONGOING,
        Some("completed") => COMPLETED,
        Some("hiatus") => ON_HIATUS,
        Some("cancelled") => CANCELLED,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_do_not_carry_details() {
        let manga: Manga = serde_json::from_str(
            r#"{"id":"a","slug":"s","title":"T","status":"ongoing","authors":[{"name":"X"}],"tags":[{"name":"Drama"}]}"#,
        )
        .unwrap();
        let listed = manga.to_list_smanga();
        assert_eq!(listed.status, 0);
        assert_eq!(listed.author, None);
        assert_eq!(listed.genre, None);
        assert_eq!(*listed.memo.get("slug").unwrap(), Value::from("s"));
        let detailed = manga.to_smanga();
        assert_eq!(detailed.status, ONGOING);
        assert_eq!(detailed.author.as_deref(), Some("X"));
        assert_eq!(detailed.genre.as_deref(), Some("Drama"));
    }

    #[test]
    fn chapter_names_combine_volume_number_and_title() {
        let chapter: Chapter =
            serde_json::from_str(r#"{"id":"c","volume":"8","number":"141"}"#).unwrap();
        assert_eq!(chapter.to_schapter().name, "Vol. 8 Ch. 141");
        let titled: Chapter = serde_json::from_str(
            r#"{"id":"c","number":"7","title":"The end","groups":[{"name":"A"},{"name":"B"}]}"#,
        )
        .unwrap();
        let chapter = titled.to_schapter();
        assert_eq!(chapter.name, "Ch. 7 - The end");
        assert_eq!(chapter.scanlator.as_deref(), Some("A, B"));
        let bare: Chapter = serde_json::from_str(r#"{"id":"c","title":"  "}"#).unwrap();
        let chapter = bare.to_schapter();
        assert_eq!(chapter.name, "Chapter");
        assert!((chapter.chapter_number + 1.0).abs() < f32::EPSILON);
        assert_eq!(chapter.scanlator, None);
    }

    #[test]
    fn pages_are_sorted_by_position() {
        let detail: ChapterDetail = serde_json::from_str(
            r#"{"pages":[{"position":2,"url":"b"},{"position":1,"replicaUrl":"a"}]}"#,
        )
        .unwrap();
        let pages = detail.into_pages();
        assert_eq!(pages.first().unwrap().image_url.as_deref(), Some("a"));
        assert_eq!(pages.get(1).unwrap().image_url.as_deref(), Some("b"));
        assert_eq!(pages.first().unwrap().index, 0);
    }

    #[test]
    fn meta_compares_page_and_total_pages() {
        let meta: Meta =
            serde_json::from_str(r#"{"page":1,"limit":100,"total":147,"totalPages":2}"#).unwrap();
        assert!(meta.has_next());
        assert_eq!(meta.total_pages(), 2);
        let last: Meta = serde_json::from_str(r#"{"page":2,"totalPages":2}"#).unwrap();
        assert!(!last.has_next());
    }

    #[test]
    fn instants_and_statuses_map_directly() {
        assert_eq!(
            instant_millis(Some("2026-12-03T11:06:25+07:00")),
            1_796_270_785_000
        );
        assert_eq!(instant_millis(Some("nope")), 0);
        assert_eq!(parse_status(Some("cancelled")), CANCELLED);
        assert_eq!(parse_status(Some("hiatus")), ON_HIATUS);
        assert_eq!(parse_status(None), 0);
    }
}
