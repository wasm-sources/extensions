use ext_common::api::{
    ChapterThumbnail, ContentAccess, ContentRating, ExtraInfo, MangaStats, SChapter, SManga,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

#[derive(Deserialize)]
pub(crate) struct GraphQlEnvelope<T> {
    pub data: Option<T>,
    #[serde(default)]
    pub errors: Option<Vec<GraphQlError>>,
}

#[derive(Deserialize)]
pub(crate) struct GraphQlError {
    pub message: String,
}

#[derive(Deserialize)]
pub(crate) struct SeriesResponse {
    #[serde(rename = "homeSection")]
    pub home_section: HomeSection,
}

#[derive(Deserialize)]
pub(crate) struct HomeSection {
    #[serde(rename = "mangaConn")]
    pub manga_conn: MangaConn,
}

#[derive(Deserialize)]
pub(crate) struct MangaConn {
    pub edges: Vec<Edge>,
    #[serde(rename = "pageInfo")]
    pub page_info: PageInfo,
}

#[derive(Deserialize)]
pub(crate) struct Edge {
    pub node: Node,
}

#[derive(Deserialize)]
pub(crate) struct PageInfo {
    #[serde(rename = "hasNextPage")]
    pub has_next_page: bool,
    #[serde(rename = "endCursor")]
    pub end_cursor: String,
}

#[derive(Deserialize)]
pub(crate) struct Node {
    pub comic: Comic,
}

#[derive(Deserialize)]
pub(crate) struct Comic {
    #[serde(rename = "comicId")]
    id: String,
    slug: String,
    title: String,
    cover: Option<Cover>,
}

impl Comic {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover.as_ref().and_then(|cover| cover.url.clone()),
            memo: slug_memo(&self.slug),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Cover {
    pub url: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct SearchResponse {
    #[serde(rename = "searchComics")]
    pub search_comics: SearchResult,
}

#[derive(Deserialize)]
pub(crate) struct SearchResult {
    pub comics: Vec<Comic>,
    #[serde(rename = "hasNextPage")]
    pub has_next_page: bool,
}

#[derive(Deserialize)]
pub(crate) struct ComicDataResponse {
    #[serde(rename = "comicVolumes")]
    pub comic_volumes: ComicVolumes,
    pub chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
pub(crate) struct ComicVolumes {
    pub comic: ComicDetails,
    pub volumes: Vec<Volume>,
}

#[derive(Deserialize)]
pub(crate) struct ComicDetails {
    #[serde(rename = "comicId")]
    id: String,
    pub slug: String,
    title: String,
    #[serde(rename = "titleJa", default)]
    title_ja: Option<String>,
    #[serde(rename = "titleSearchLatin", default)]
    title_search_latin: Option<String>,
    synopsis: Option<String>,
    rating: Option<i32>,
    creators: Option<Vec<String>>,
    publisher: Option<String>,
    completed: Option<bool>,
    #[serde(rename = "totalLikes", default)]
    total_likes: Option<i64>,
    cover: Option<Cover>,
    genres: Option<Vec<Genre>>,
}

impl ComicDetails {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        let description = self
            .synopsis
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let alt_titles: Vec<String> =
            [self.title_ja.as_deref(), self.title_search_latin.as_deref()]
                .into_iter()
                .flatten()
                .filter(|title| !title.trim().is_empty())
                .map(str::to_owned)
                .collect();
        let genres: Vec<String> = self
            .genres
            .as_ref()
            .map_or_default(|items| items.iter().map(|genre| genre.name.clone()).collect());
        let mut extra_info = Vec::new();
        if let Some(publisher) = self.publisher.as_ref().filter(|value| !value.is_empty()) {
            extra_info.push(ExtraInfo {
                label: "Publisher".to_owned(),
                value: publisher.clone(),
            });
        }
        if let Some(rating) = self.rating.filter(|value| *value > 0) {
            extra_info.push(ExtraInfo {
                label: "Age limit".to_owned(),
                value: format!("{rating}+"),
            });
        }
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            alt_titles,
            thumbnail_url: self.cover.as_ref().and_then(|cover| cover.url.clone()),
            artist: None,
            author: self.creators.as_ref().map(|creators| creators.join(", ")),
            description,
            genre: None,
            genres,
            original_language: Some("ja".to_owned()),
            content_rating: match self.rating {
                Some(0) => Some(ContentRating::Everyone),
                Some(13) => Some(ContentRating::Teen),
                Some(16) => Some(ContentRating::Mature),
                Some(18) => Some(ContentRating::Adults),
                _ => None,
            },
            extra_info,
            stats: MangaStats {
                views: None,
                likes: self.total_likes,
                followers: None,
            },
            status: if self.completed == Some(true) { 2 } else { 1 },
            update_strategy: ext_common::api::UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: slug_memo(&self.slug),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Genre {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    #[serde(rename = "comicId")]
    comic_id: String,
    #[serde(rename = "chapterNumber")]
    number: i32,
    #[serde(rename = "linkVolumeNumber", default)]
    link_volume_number: Option<i32>,
    name: String,
    purchased: Option<bool>,
    free: Option<bool>,
    #[serde(rename = "releasesAt")]
    releases_at: Option<String>,
    #[serde(default)]
    cover: Option<Cover>,
}

impl Chapter {
    #[must_use]
    pub(crate) fn is_locked(&self) -> bool {
        self.purchased == Some(false) && self.free == Some(false)
    }

    #[must_use]
    pub(crate) fn to_schapter(&self, comic_slug: &str) -> SChapter {
        let name = if self.name.is_empty() {
            format!("Chapter {}", self.number)
        } else {
            self.name.clone()
        };
        SChapter {
            url: self.number.to_string(),
            name,
            chapter_number: chapter_number(self.number),
            volume: self.link_volume_number.map(|value| value.to_string()),
            number: Some(self.number.to_string()),
            content_access: if self.is_locked() {
                ContentAccess::Locked
            } else {
                ContentAccess::Open
            },
            thumbnail: self
                .cover
                .as_ref()
                .and_then(|cover| cover.url.as_deref())
                .and_then(|url| ChapterThumbnail::clamped(url, 2.0 / 3.0)),
            scanlator: None,
            date_upload: parse_instant(self.releases_at.as_deref()),
            memo: memo([
                ("type", json!("chapter")),
                ("comicId", json!(self.comic_id)),
                ("slug", json!(comic_slug)),
            ]),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Volume {
    #[serde(rename = "comicId")]
    comic_id: String,
    #[serde(rename = "volumeNumber")]
    number: i32,
    eisbn: Option<String>,
    slug: String,
    name: String,
    #[serde(rename = "trialPage")]
    trial_page: Option<i32>,
    purchased: Option<bool>,
    free: Option<bool>,
    #[serde(rename = "releasesAt")]
    releases_at: Option<String>,
    #[serde(default)]
    cover: Option<Cover>,
}

impl Volume {
    #[must_use]
    pub(crate) fn is_locked(&self) -> bool {
        self.purchased == Some(false) && self.free == Some(false)
    }

    fn is_preview(&self) -> bool {
        self.is_locked() && self.trial_page.is_some_and(|trial| trial > 0)
    }

    #[must_use]
    pub(crate) fn to_schapter(&self, comic_slug: &str) -> SChapter {
        let preview = if self.is_preview() { "(Preview) " } else { "" };
        let name = if self.name.is_empty() {
            "Oneshot"
        } else {
            &self.name
        };
        let slug = if self.slug.is_empty() {
            comic_slug.to_owned()
        } else {
            format!("{comic_slug}-{}", self.slug)
        };
        SChapter {
            url: self
                .eisbn
                .clone()
                .unwrap_or_else(|| self.number.to_string()),
            name: format!("{preview}{name}"),
            chapter_number: chapter_number(self.number),
            volume: Some(self.number.to_string()),
            number: Some(self.number.to_string()),
            content_access: if self.is_locked() {
                ContentAccess::Locked
            } else {
                ContentAccess::Open
            },
            thumbnail: self
                .cover
                .as_ref()
                .and_then(|cover| cover.url.as_deref())
                .and_then(|url| ChapterThumbnail::clamped(url, 2.0 / 3.0)),
            scanlator: None,
            date_upload: parse_instant(self.releases_at.as_deref()),
            memo: memo([
                ("type", json!("volume")),
                ("comicId", json!(self.comic_id)),
                ("slug", json!(slug)),
                ("volumeNumber", json!(self.number)),
            ]),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ViewerResponse {
    #[serde(alias = "manga")]
    pub chapter: Viewer,
}

#[derive(Deserialize)]
pub(crate) struct Viewer {
    pub contents: Option<serde_json::Value>,
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "SChapter.chapter_number is f32 and the site sends small integers"
)]
fn chapter_number(value: i32) -> f32 {
    value as f32
}

fn slug_memo(slug: &str) -> Map<String, Value> {
    memo([("slug", json!(slug))])
}

fn memo<const N: usize>(pairs: [(&str, Value); N]) -> Map<String, Value> {
    pairs
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

fn parse_instant(value: Option<&str>) -> i64 {
    value
        .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comic_to_smanga_keeps_the_slug_memo() {
        let comic: Comic = serde_json::from_str(
            r#"{"comicId":"id","slug":"a-slug","title":"T","cover":{"url":"https://x/y.jpg"}}"#,
        )
        .expect("comic");
        let manga = comic.to_smanga();
        assert_eq!(manga.url, "id");
        assert_eq!(manga.thumbnail_url.as_deref(), Some("https://x/y.jpg"));
        assert_eq!(manga.memo.get("slug"), Some(&json!("a-slug")));
    }

    #[test]
    fn details_sets_metadata_and_extra_info() {
        let details: ComicDetails = serde_json::from_str(
            r#"{"comicId":"id","slug":"s","title":"T","synopsis":"S","rating":16,"publisher":"P","completed":true,"genres":[{"name":"A"},{"name":"B"}]}"#,
        )
        .expect("details");
        let manga = details.to_smanga();
        assert_eq!(manga.url, "id");
        assert_eq!(manga.description.as_deref(), Some("S"));
        assert_eq!(manga.genre, None);
        assert_eq!(manga.genres, vec!["A", "B"]);
        assert_eq!(manga.status, 2);
        assert_eq!(manga.author, None);
    }

    #[test]
    fn locked_chapter_sets_content_access() {
        let chapter: Chapter = serde_json::from_str(
            r#"{"comicId":"c","chapterNumber":119,"name":"MISCHIEF","purchased":false,"free":false,"releasesAt":"2026-07-17T00:00:00Z"}"#,
        )
        .expect("chapter");
        let parsed = chapter.to_schapter("slug");
        assert_eq!(parsed.url, "119");
        assert_eq!(parsed.name, "MISCHIEF");
        assert_eq!(parsed.content_access, ContentAccess::Locked);
        assert_eq!(parsed.chapter_number, 119.0);
        assert!(parsed.date_upload > 0);
        assert_eq!(parsed.memo.get("type"), Some(&json!("chapter")));
    }

    #[test]
    fn volume_slug_and_preview() {
        let volume: Volume = serde_json::from_str(
            r#"{"comicId":"c","volumeNumber":1,"eisbn":null,"slug":"vol-1","name":"","trialPage":3,"purchased":false,"free":false}"#,
        )
        .expect("volume");
        let parsed = volume.to_schapter("comic");
        assert_eq!(parsed.url, "1");
        assert_eq!(parsed.name, "(Preview) Oneshot");
        assert_eq!(parsed.memo.get("slug"), Some(&json!("comic-vol-1")));
        assert_eq!(parsed.memo.get("volumeNumber"), Some(&json!(1)));
    }
}
