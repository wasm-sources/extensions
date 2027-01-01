use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

const HOST_OFFSET_SECONDS: i32 = 7 * 3600;

#[derive(Deserialize)]
pub(crate) struct ListingResponse {
    #[serde(default)]
    pub data: Option<ListingData>,
}

#[derive(Deserialize)]
pub(crate) struct ListingData {
    pub items: Vec<Manga>,
    #[serde(default)]
    pub pagination: Option<Pagination>,
}

#[derive(Deserialize)]
pub(crate) struct TopViewsResponse {
    #[serde(default)]
    pub data: Option<TopViewsData>,
}

#[derive(Deserialize)]
pub(crate) struct TopViewsData {
    pub items: Vec<Manga>,
}

#[derive(Deserialize)]
pub(crate) struct SingleMangaResponse {
    #[serde(default)]
    pub data: Option<Manga>,
}

#[derive(Deserialize)]
pub(crate) struct SingleChapterResponse {
    #[serde(default)]
    pub data: Option<SingleData>,
}

#[derive(Deserialize)]
pub(crate) struct SingleData {
    #[serde(default)]
    pub chapter: Option<ChapterDetails>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterListResponse {
    #[serde(default)]
    pub data: Option<ChapterListData>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterListData {
    pub items: Vec<ChapterItem>,
    #[serde(default)]
    pub pagination: Option<Pagination>,
}

#[derive(Deserialize)]
pub(crate) struct Pagination {
    #[serde(default)]
    has_next: bool,
    #[serde(default)]
    total_pages: i32,
}

impl Pagination {
    #[must_use]
    pub(crate) fn has_next(&self) -> bool {
        self.has_next
    }

    #[must_use]
    pub(crate) fn total_pages(&self) -> i32 {
        self.total_pages
    }
}

#[derive(Deserialize)]
pub(crate) struct Manga {
    subtitle: Option<String>,
    alt_titles: Option<Vec<String>>,
    synonyms: Option<Vec<Synonym>>,
    score: Option<serde_json::Value>,
    is_erotic: Option<i32>,
    types: Option<Vec<i32>>,
    demography: Option<Vec<i32>>,
    slug: String,
    title: String,
    #[serde(default)]
    overview: Option<String>,
    #[serde(default)]
    cover: Option<String>,
    #[serde(default)]
    author: Option<Vec<Author>>,
    #[serde(default)]
    status: Option<Vec<i32>>,
    #[serde(default)]
    genres: Option<Vec<i32>>,
}

#[derive(Deserialize)]
struct Synonym {
    text: String,
}
#[derive(Clone, Deserialize)]
struct Author {
    #[serde(default)]
    name: String,
}

#[derive(Clone, Deserialize)]
pub(crate) struct ChapterItem {
    pub id: i64,
    #[serde(deserialize_with = "chapter_text")]
    chapter_number: String,
    group: Option<Author>,
    title: String,
    slug: String,
    #[serde(default)]
    release_date: Option<String>,
}

fn chapter_text<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    match serde_json::Value::deserialize(d)? {
        serde_json::Value::String(s) => Ok(s),
        serde_json::Value::Number(n) => Ok(n.to_string()),
        serde_json::Value::Bool(_)
        | serde_json::Value::Null
        | serde_json::Value::Object(_)
        | serde_json::Value::Array(_) => Err(serde::de::Error::custom("invalid chapter number")),
    }
}
impl ChapterItem {
    #[must_use]
    pub(crate) fn to_schapter(&self, manga_slug: &str) -> SChapter {
        let clean_title = self.title.trim();
        let mut name = format!("#{}", self.chapter_number);
        if !clean_title.is_empty() {
            name.push_str(" - ");
            name.push_str(clean_title);
        }
        SChapter {
            url: format!("{manga_slug}/{}#{}", self.slug, self.id),
            name,
            number: self
                .chapter_number
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .map(ext_common::metadata::chapter_number_string),
            scanlators: self.group.iter().map(|g| g.name.clone()).collect(),
            chapter_number: self.chapter_number.parse::<f32>().unwrap_or(-1.0),
            date_upload: release_millis(self.release_date.as_deref()),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDetails {
    jit: String,
    images: Vec<ChapterImage>,
}

impl ChapterDetails {
    #[must_use]
    pub(crate) fn jit(&self) -> &str {
        &self.jit
    }

    #[must_use]
    pub(crate) fn images_sorted(&self) -> Vec<String> {
        let mut images: Vec<&ChapterImage> = self.images.iter().collect();
        images.sort_by_key(|image| image.page_number);
        images.iter().map(|image| image.image_url.clone()).collect()
    }
}

#[derive(Deserialize)]
struct ChapterImage {
    image_url: String,
    page_number: i32,
}

const ONGOING: i32 = 12;
const COMPLETED: i32 = 19;
const ON_HIATUS: i32 = 174;
const CANCELLED: i32 = 198;

impl Manga {
    #[must_use]
    pub(crate) fn to_smanga(&self, genres: &[(&str, &str)], uploads_url: &str) -> Option<SManga> {
        let slug = self.slug.trim();
        if slug.is_empty() {
            return None;
        }
        let title = self.title.trim();
        if title.is_empty() {
            return None;
        }
        let genre = self.genres.as_ref().map(|ids| {
            ids.iter()
                .filter_map(|id| {
                    let key = id.to_string();
                    genres
                        .iter()
                        .find(|(_, value)| *value == key)
                        .map(|(name, _)| *name)
                })
                .collect::<Vec<_>>()
                .join(", ")
        });
        let mut labels = Vec::new();
        for (ids, table) in [
            (&self.types, crate::labels::TYPES),
            (&self.demography, crate::labels::DEMOGRAPHIES),
            (&self.genres, crate::labels::GENRES),
        ] {
            for id in ids.iter().flatten() {
                if let Some((_, name)) = table.iter().find(|(key, _)| key == id)
                    && !labels.contains(&name.to_string())
                {
                    labels.push(name.to_string());
                }
            }
        }
        let authors = self
            .author
            .as_ref()
            .map(|authors| {
                let mut names: Vec<String> = Vec::new();
                for author in authors {
                    let name = author.name.trim();
                    if !name.is_empty() && !names.contains(&name.to_owned()) {
                        names.push(name.to_owned());
                    }
                }
                names.join(", ")
            })
            .filter(|joined| !joined.is_empty());
        let description = self
            .overview
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        Some(SManga {
            url: slug.to_owned(),
            title: Some(title.to_owned()),
            thumbnail_url: thumbnail(self.cover.as_deref(), uploads_url),
            alt_titles: self
                .alt_titles
                .iter()
                .flatten()
                .cloned()
                .chain(self.synonyms.iter().flatten().map(|s| s.text.clone()))
                .chain(self.subtitle.iter().cloned())
                .filter(|s| !s.trim().is_empty())
                .collect(),
            original_language: labels
                .iter()
                .find_map(|s| ext_common::metadata::comic_type_language(s))
                .map(str::to_owned),
            genres: labels,
            content_rating: (self.is_erotic == Some(1))
                .then_some(ext_common::api::ContentRating::Adults),
            rating: self
                .score
                .as_ref()
                .and_then(|s| s.as_f64().or_else(|| s.as_str()?.parse().ok()))
                .filter(|s| *s > 0.0)
                .and_then(|s| ext_common::metadata::rating_from_scale(s, 10.0, None)),
            description,
            genre: genre.filter(|value| !value.is_empty()),
            author: authors,
            status: parse_status(self.status.as_deref()),
            ..SManga::default()
        })
    }
}

fn parse_status(status: Option<&[i32]>) -> i32 {
    let Some(status) = status else {
        return 0;
    };
    if status
        .iter()
        .any(|n| matches!(*n, ONGOING | 12856 | 12866 | 12869))
    {
        1
    } else if status.iter().any(|n| matches!(*n, COMPLETED | 12874)) {
        2
    } else if status.contains(&ON_HIATUS) {
        6
    } else if status.contains(&CANCELLED) {
        5
    } else {
        0
    }
}

#[must_use]
pub(crate) fn thumbnail(cover: Option<&str>, uploads_url: &str) -> Option<String> {
    let path = cover.map_or("", str::trim);
    if path.is_empty() {
        return None;
    }
    if path.to_lowercase().starts_with("http") {
        return Some(path.to_owned());
    }
    Some(format!("{uploads_url}/{}", path.trim_start_matches('/')))
}

#[must_use]
pub(crate) fn release_millis(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    let Ok(naive) = NaiveDateTime::parse_from_str(raw.trim(), "%Y-%m-%d %H:%M:%S") else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(HOST_OFFSET_SECONDS) else {
        return 0;
    };
    zone.from_local_datetime(&naive)
        .earliest()
        .map_or(0, |value| value.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GENRES: &[(&str, &str)] = &[("Comedia", "4"), ("Ecchi", "32"), ("Romance", "16")];

    #[test]
    fn mangas_need_a_slug_and_a_title() {
        let missing_slug: Manga = serde_json::from_str(r#"{"slug":"  ","title":"T"}"#).unwrap();
        assert!(missing_slug.to_smanga(GENRES, "https://x/u").is_none());
        let missing_title: Manga = serde_json::from_str(r#"{"slug":"a","title":" "}"#).unwrap();
        assert!(missing_title.to_smanga(GENRES, "https://x/u").is_none());
    }

    #[test]
    fn details_map_genres_authors_and_status() {
        let manga: Manga = serde_json::from_str(
            r#"{"slug":"a","title":" T ","overview":" o ","cover":"/c.webp",
                "author":[{"name":" X "},{"name":"X"},{"name":" "}],"status":[19],"genres":[4,9999,16]}"#,
        )
        .unwrap();
        let manga = manga.to_smanga(GENRES, "https://x/uploads").unwrap();
        assert_eq!(manga.title.as_deref(), Some("T"));
        assert_eq!(manga.description.as_deref(), Some("o"));
        assert_eq!(manga.author.as_deref(), Some("X"));
        assert_eq!(manga.genre.as_deref(), Some("Comedia, Romance"));
        assert_eq!(manga.status, 2);
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://x/uploads/c.webp")
        );
    }

    #[test]
    fn thumbnails_keep_absolute_urls() {
        assert_eq!(
            thumbnail(Some("HTTP://a/b.webp"), "https://x/u").as_deref(),
            Some("HTTP://a/b.webp")
        );
        assert_eq!(thumbnail(Some("  "), "https://x/u"), None);
        assert_eq!(thumbnail(None, "https://x/u"), None);
    }

    #[test]
    fn chapters_carry_the_id_fragment_and_number() {
        let item: ChapterItem = serde_json::from_str(
            r#"{"id":510493,"chapter_number":"215.50","title":" Epílogo ","slug":"epilogo",
                "release_date":"2025-05-19 00:00:00"}"#,
        )
        .unwrap();
        let chapter = item.to_schapter("circles");
        assert_eq!(chapter.url, "circles/epilogo#510493");
        assert_eq!(chapter.name, "#215.50 - Epílogo");
        assert!((chapter.chapter_number - 215.5).abs() < f32::EPSILON);
        assert_eq!(chapter.date_upload, 1_747_587_600_000);
        let untitled: ChapterItem =
            serde_json::from_str(r#"{"id":1,"chapter_number":"x","title":"  ","slug":"s"}"#)
                .unwrap();
        let chapter = untitled.to_schapter("m");
        assert_eq!(chapter.name, "#x");
        assert!((chapter.chapter_number + 1.0).abs() < f32::EPSILON);
        assert_eq!(chapter.date_upload, 0);
    }

    #[test]
    fn chapter_images_are_sorted_by_page() {
        let details: ChapterDetails = serde_json::from_str(
            r#"{"jit":"a/b","images":[{"image_url":"2.webp","page_number":2},{"image_url":"1.webp","page_number":1}]}"#,
        )
        .unwrap();
        assert_eq!(details.jit(), "a/b");
        assert_eq!(details.images_sorted(), vec!["1.webp", "2.webp"]);
    }

    #[test]
    fn pagination_reports_the_counts() {
        let page: ChapterListResponse = serde_json::from_str(
            r#"{"data":{"items":[],"pagination":{"has_next":true,"total_pages":9}}}"#,
        )
        .unwrap();
        let pagination = page.data.unwrap().pagination.unwrap();
        assert!(pagination.has_next());
        assert_eq!(pagination.total_pages(), 9);
    }
}
