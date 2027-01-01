use chrono::DateTime;
use ext_common::api::{Page, SChapter, SManga};
use serde::Deserialize;
use serde_json::{Map, Value};

const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;

#[derive(Deserialize)]
pub(crate) struct WorksResponse {
    meta: WorksMeta,
    #[serde(default)]
    items: Option<Vec<Work>>,
}

impl WorksResponse {
    #[must_use]
    pub(crate) fn into_page(self) -> (Vec<SManga>, bool) {
        let mangas = self
            .items
            .unwrap_or_default()
            .iter()
            .filter(|work| work.kind != "video")
            .map(Work::to_smanga)
            .collect();
        let has_next = self.meta.pagy.page < self.meta.pagy.pages;
        (mangas, has_next)
    }
}

#[derive(Deserialize)]
struct WorksMeta {
    pagy: Pagy,
}

#[derive(Deserialize)]
struct Pagy {
    page: i32,
    pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct TopWorksResponse {
    #[serde(default)]
    items: Option<Vec<Work>>,
}

impl TopWorksResponse {
    #[must_use]
    pub(crate) fn into_mangas(self) -> Vec<SManga> {
        self.items
            .unwrap_or_default()
            .iter()
            .filter(|work| work.kind != "video")
            .map(Work::to_smanga)
            .collect()
    }
}

#[derive(Deserialize)]
pub(crate) struct Work {
    horizontal_cover_url: Option<String>,
    names: Option<Vec<WorkTag>>,
    views_count: Option<i64>,
    workable_type: Option<String>,
    pub id: i32,
    kind: String,
    name: String,
    #[serde(default)]
    author_name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    cover_url: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    tags: Option<Vec<WorkTag>>,
    #[serde(default)]
    metadata: Option<Metadata>,
    #[serde(default)]
    pub workable_id: Option<i32>,
}

impl Work {
    #[must_use]
    pub(crate) fn is_album(&self) -> bool {
        self.kind == "album"
    }

    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        let mut seen = std::collections::HashSet::new();
        let genres: Vec<_> = self.tags.iter().flatten().map(|t| t.name.clone()).collect();
        SManga {
            url: self.id.to_string(),
            title: Some(self.name.clone()),
            author: self.author_name.clone(),
            description: self.description.as_deref().and_then(|value| {
                let mut builder = ext_common::markdown::MarkdownDescription::default();
                builder.description_text(value);
                builder.build()
            }),
            thumbnail_url: self.cover_url.clone(),
            genre: None,
            original_language: self
                .workable_type
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .or_else(|| {
                    genres
                        .iter()
                        .find_map(|v| ext_common::metadata::comic_type_language(v))
                })
                .map(str::to_owned),
            genres,
            content_rating: Some(ext_common::api::ContentRating::Adults),
            banner: self
                .horizontal_cover_url
                .clone()
                .filter(|s| !s.trim().is_empty()),
            alt_titles: self
                .names
                .iter()
                .flatten()
                .map(|a| a.name.trim())
                .filter(|s| {
                    !s.is_empty() && !s.eq_ignore_ascii_case(self.name.trim()) && seen.insert(*s)
                })
                .map(str::to_owned)
                .collect(),
            stats: ext_common::api::MangaStats {
                views: self.views_count,
                ..Default::default()
            },
            extra_info: [(
                "Số chương",
                self.metadata
                    .as_ref()
                    .and_then(|m| m.chapters_count)
                    .map(|v| v.to_string()),
            )]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|v| !v.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.into(),
                        value,
                    })
            })
            .collect(),
            status: self.status_code(),
            memo: self.to_memo(),
            ..SManga::default()
        }
    }

    fn status_code(&self) -> i32 {
        if self.status.as_deref() == Some("completed") {
            return COMPLETED;
        }
        let counted = self
            .metadata
            .as_ref()
            .is_some_and(|meta| meta.chapters_count.is_some() || meta.photos_count.is_some());
        if counted { ONGOING } else { 0 }
    }

    #[must_use]
    pub(crate) fn to_memo(&self) -> Map<String, Value> {
        let mut memo = Map::new();
        memo.insert("workId".to_owned(), Value::from(self.id));
        memo.insert("kind".to_owned(), Value::from(self.kind.clone()));
        if let Some(workable_id) = self.workable_id {
            memo.insert("workableId".to_owned(), Value::from(workable_id));
        }
        memo
    }
}

#[derive(Deserialize)]
struct Metadata {
    #[serde(default)]
    chapters_count: Option<i32>,
    #[serde(default)]
    photos_count: Option<i32>,
}

#[derive(Deserialize)]
struct WorkTag {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct Manga {
    #[serde(default)]
    chapters: Option<Vec<Chapter>>,
}

impl Manga {
    #[must_use]
    pub(crate) fn into_chapters(self, work_id: i32) -> Vec<SChapter> {
        let mut chapters: Vec<Chapter> = self
            .chapters
            .unwrap_or_default()
            .into_iter()
            .filter(|chapter| {
                matches!(
                    chapter.processing_status.as_deref(),
                    None | Some("processed")
                )
            })
            .collect();
        chapters.sort_by_key(|chapter| std::cmp::Reverse(chapter.order));
        chapters
            .iter()
            .map(|chapter| chapter.to_s_chapter(work_id))
            .collect()
    }
}

#[derive(Deserialize)]
struct Chapter {
    views_count: Option<i64>,
    id: i32,
    #[serde(default)]
    name: Option<String>,
    number: String,
    order: i32,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    processing_status: Option<String>,
}

impl Chapter {
    fn to_s_chapter(&self, work_id: i32) -> SChapter {
        let display_name = self
            .name
            .as_deref()
            .filter(|name| !name.trim().is_empty())
            .map_or_else(|| format!("Chapter {}", self.number), str::to_owned);
        SChapter {
            url: format!("/works/{work_id}/chapters/{}", self.id),
            name: display_name,
            number: self
                .number
                .parse()
                .ok()
                .map(ext_common::metadata::chapter_number_string),
            stats: ext_common::api::ChapterStats {
                views: self.views_count,
                likes: None,
            },
            chapter_number: self.number.parse::<f32>().unwrap_or(-1.0),
            date_upload: instant_millis(self.created_at.as_deref()),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDetail {
    #[serde(default)]
    pages: Option<Vec<ImagePage>>,
}

impl ChapterDetail {
    #[must_use]
    pub(crate) fn into_pages(self) -> Vec<Page> {
        let mut pages = self.pages.unwrap_or_default();
        pages.sort_by_key(|page| page.order);
        pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.image_url.clone()),
                music_key: None,
            })
            .collect()
    }
}

#[derive(Deserialize)]
struct ImagePage {
    order: i32,
    image_url: String,
}

#[derive(Deserialize)]
pub(crate) struct Album {
    id: i32,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    meta: Option<AlbumMeta>,
    #[serde(default)]
    photos: Option<Vec<ImagePage>>,
}

impl Album {
    #[must_use]
    pub(crate) fn photos_total(&self) -> usize {
        match self.meta.as_ref().and_then(|meta| meta.photos.as_ref()) {
            Some(photos) => photos.total,
            None => self.photo_count(),
        }
    }

    #[must_use]
    pub(crate) fn photo_count(&self) -> usize {
        self.photos.as_ref().map_or(0, Vec::len)
    }

    #[must_use]
    pub(crate) fn photos(&self) -> Vec<(i32, String)> {
        self.photos
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|photo| (photo.order, photo.image_url.clone()))
            .collect()
    }

    #[must_use]
    pub(crate) fn to_s_chapter(&self, work_id: i32) -> SChapter {
        let mut memo = Map::new();
        memo.insert("albumId".to_owned(), Value::from(self.id));
        SChapter {
            url: format!("/works/{work_id}"),
            name: "Oneshot".to_owned(),
            number: Some("1".into()),
            chapter_number: 1.0,
            date_upload: instant_millis(self.updated_at.as_deref()),
            memo,
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
struct AlbumMeta {
    #[serde(default)]
    photos: Option<AlbumPhotos>,
}

#[derive(Deserialize)]
struct AlbumPhotos {
    total: usize,
}

#[must_use]
pub(crate) fn instant_millis(raw: Option<&str>) -> i64 {
    raw.and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(json: &str) -> Work {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn status_prefers_completed_then_counters_then_unknown() {
        let completed = work(r#"{"id":1,"kind":"manga","name":"a","status":"completed"}"#);
        assert_eq!(completed.to_smanga().status, COMPLETED);
        let ongoing = work(r#"{"id":1,"kind":"manga","name":"a","metadata":{"photos_count":3}}"#);
        assert_eq!(ongoing.to_smanga().status, ONGOING);
        let unknown = work(r#"{"id":1,"kind":"manga","name":"a","metadata":{}}"#);
        assert_eq!(unknown.to_smanga().status, 0);
    }

    #[test]
    fn memo_keeps_the_optional_workable_id() {
        let plain = work(r#"{"id":12,"kind":"manga","name":"a"}"#);
        assert_eq!(plain.to_memo().len(), 2);
        let linked = work(r#"{"id":12,"kind":"manga","name":"a","workable_id":9}"#);
        assert_eq!(*linked.to_memo().get("workableId").unwrap(), Value::from(9));
        assert!(!linked.is_album());
    }

    #[test]
    fn genre_joins_tags_and_stays_empty_without_them() {
        let tagged =
            work(r#"{"id":1,"kind":"manga","name":"a","tags":[{"name":"x"},{"name":"y"}]}"#);
        assert_eq!(
            tagged.to_smanga().genres,
            vec!["x".to_owned(), "y".to_owned()]
        );
        let untagged = work(r#"{"id":1,"kind":"manga","name":"a"}"#);
        assert_eq!(untagged.to_smanga().genres, Vec::<String>::new());
    }

    #[test]
    fn chapters_are_newest_first_and_skip_unprocessed() {
        let manga: Manga = serde_json::from_str(
            r#"{"chapters":[
                {"id":1,"number":"1","order":1,"created_at":"2025-11-29T02:15:11.058Z"},
                {"id":2,"number":"2","order":2,"processing_status":"processing"},
                {"id":3,"number":"x","order":3,"name":"  ","processing_status":"processed"}
            ]}"#,
        )
        .unwrap();
        let chapters = manga.into_chapters(7);
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters.first().unwrap().url, "/works/7/chapters/3");
        assert!((chapters.first().unwrap().chapter_number + 1.0).abs() < f32::EPSILON);
        assert_eq!(chapters.first().unwrap().name, "Chapter x");
        assert_eq!(chapters.get(1).unwrap().date_upload, 1_764_382_511_058);
    }

    #[test]
    fn pages_are_indexed_in_order() {
        let detail: ChapterDetail = serde_json::from_str(
            r#"{"pages":[{"order":2,"image_url":"b"},{"order":1,"image_url":"a"}]}"#,
        )
        .unwrap();
        let pages = detail.into_pages();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages.first().unwrap().index, 0);
        assert_eq!(pages.first().unwrap().image_url.as_deref(), Some("a"));
    }

    #[test]
    fn album_total_falls_back_to_the_page_size() {
        let listed: Album =
            serde_json::from_str(r#"{"id":3,"photos":[{"order":1,"image_url":"a"}]}"#).unwrap();
        assert_eq!(listed.photos_total(), 1);
        assert_eq!(listed.photo_count(), 1);
        let counted: Album =
            serde_json::from_str(r#"{"id":3,"meta":{"photos":{"total":5}},"photos":[]}"#).unwrap();
        assert_eq!(counted.photos_total(), 5);
        assert_eq!(
            *counted.to_s_chapter(4).memo.get("albumId").unwrap(),
            Value::from(3)
        );
    }

    #[test]
    fn instants_parse_or_fall_back_to_zero() {
        assert_eq!(
            instant_millis(Some("2025-11-29T02:15:11.058Z")),
            1_764_382_511_058
        );
        assert_eq!(instant_millis(Some("not a date")), 0);
        assert_eq!(instant_millis(None), 0);
    }
}
