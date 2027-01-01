use std::sync::LazyLock;

use ext_common::api::{
    ChapterStats, ChapterThumbnail, ContentAccess, ContentRating, MangaStats, SChapter, SManga,
    SourceError,
};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value};

const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

pub(crate) fn parse_ranking(value: &Value) -> Result<Vec<SManga>, SourceError> {
    let children = value
        .get("children")
        .and_then(Value::as_array)
        .ok_or_else(|| SourceError::Other("ranking response missing children".to_owned()))?;
    let mut mangas = Vec::with_capacity(children.len());
    for entry in children {
        let tuple = entry
            .as_array()
            .ok_or_else(|| SourceError::Other("ranking child is not an array".to_owned()))?;
        let hash = tuple
            .get(2)
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("ranking child missing hash".to_owned()))?
            .to_owned();
        let img = find_img(entry)
            .ok_or_else(|| SourceError::Other("ranking child missing img".to_owned()))?;
        let alt = img
            .get("alt")
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("ranking img missing alt".to_owned()))?
            .to_owned();
        let src = img.get("src").and_then(Value::as_str);
        let src_set = img.get("srcSet").and_then(Value::as_str);
        mangas.push(SManga {
            url: hash,
            title: Some(alt),
            thumbnail_url: ranking_thumbnail(src, src_set),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn find_img(value: &Value) -> Option<&Map<String, Value>> {
    match value {
        Value::Object(map) => {
            if map.contains_key("src") {
                return Some(map);
            }
            map.values().find_map(find_img)
        }
        Value::Array(items) => items.iter().find_map(find_img),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

fn ranking_thumbnail(src: Option<&str>, src_set: Option<&str>) -> Option<String> {
    src_set
        .map(|set| {
            let tail = set.rsplit_once(", ").map_or(set, |(_, after)| after);
            tail.split(' ').next().unwrap_or(tail).to_owned()
        })
        .or_else(|| src.map(ToOwned::to_owned))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchApiResponse {
    pub search_result: SearchResult,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchResult {
    pub series: SeriesResult,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesResult {
    pub total: i32,
    pub series: Vec<SeriesSummary>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ApiResponse {
    pub series: SeriesData,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesData {
    pub summary: SeriesSummary,
    #[serde(default)]
    pub episodes: Vec<Episode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesSummary {
    id: String,
    name: String,
    description: Option<String>,
    author: Option<Vec<Author>>,
    images: Option<Vec<SeriesImage>>,
    tag: Option<Vec<Tag>>,
    status: Option<String>,
    is_completed: Option<bool>,
    is_sexual_expression: Option<bool>,
    is_extreme_expression: Option<bool>,
    num_favorite: Option<i64>,
    num_likes_total: Option<i64>,
}

impl SeriesSummary {
    pub(crate) fn into_smanga(self) -> Result<SManga, SourceError> {
        let authors = self.author.unwrap_or_default();
        let author = (!authors.is_empty()).then(|| {
            authors
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        });
        let artists: Vec<&str> = authors
            .iter()
            .filter(|item| item.is_artist())
            .map(|item| item.name.as_str())
            .collect();
        let artist = if artists.is_empty() {
            author.clone()
        } else {
            Some(artists.join(", "))
        };
        let description = match self.description {
            Some(raw) if !raw.trim().is_empty() => {
                let nodes: Vec<DescriptionNode> = serde_json::from_str(&raw).map_err(|error| {
                    SourceError::Other(format!("invalid description json: {error}"))
                })?;
                Some(
                    nodes
                        .iter()
                        .map(|node| {
                            node.children
                                .iter()
                                .map(|child| child.resolve_text().unwrap_or_default())
                                .collect::<String>()
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                )
            }
            _ => None,
        };
        let genres: Vec<String> = self
            .tag
            .unwrap_or_default()
            .into_iter()
            .map(|tag| tag.name)
            .collect();
        let genre = (!genres.is_empty()).then(|| genres.join(", "));
        let thumbnail_url = self
            .images
            .and_then(|images| images.into_iter().next().map(|img| img.url));
        let status = if self.is_completed == Some(true)
            || matches!(self.status.as_deref(), Some("完結" | "読み切り"))
        {
            STATUS_COMPLETED
        } else {
            STATUS_ONGOING
        };
        let content_rating = if self.is_sexual_expression == Some(true)
            || self.is_extreme_expression == Some(true)
        {
            Some(ContentRating::Mature)
        } else {
            None
        };
        let manga_stats = MangaStats {
            views: None,
            likes: self.num_likes_total,
            followers: self.num_favorite,
        };
        Ok(SManga {
            url: self.id,
            title: Some(self.name),
            artist,
            author,
            description,
            genre,
            genres,
            status,
            thumbnail_url,
            content_rating,
            stats: manga_stats,
            ..SManga::default()
        })
    }
}

#[derive(Deserialize)]
struct Author {
    name: String,
    #[serde(default)]
    role: Option<String>,
}

impl Author {
    fn is_artist(&self) -> bool {
        matches!(
            self.role.as_deref(),
            Some(
                "漫画"
                    | "まんが"
                    | "作画"
                    | "画"
                    | "著"
                    | "著者"
                    | "Comic"
                    | "Manga"
                    | "Art & Story"
            )
        )
    }
}

#[derive(Deserialize)]
struct SeriesImage {
    url: String,
}

#[derive(Deserialize)]
struct Tag {
    name: String,
}

#[derive(Deserialize)]
struct DescriptionNode {
    children: Vec<DescriptionChild>,
}

#[derive(Deserialize)]
struct DescriptionChild {
    text: Option<String>,
    url: Option<String>,
    children: Option<Vec<Self>>,
}

impl DescriptionChild {
    fn resolve_text(&self) -> Option<String> {
        if let Some(text) = &self.text {
            return Some(text.clone());
        }
        if let Some(children) = &self.children {
            let inner: String = children
                .iter()
                .map(|child| child.resolve_text().unwrap_or_default())
                .collect();
            return Some(match &self.url {
                Some(url) => format!("[{inner}]({url})"),
                None => inner,
            });
        }
        None
    }
}

static PART_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    #[expect(clippy::expect_used, reason = "compile-time constant regex")]
    Regex::new(r"([0-9]+)話?-?([①-⑨])$").expect("valid part regex")
});

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Episode {
    pub id: String,
    title: String,
    date_published: Option<i64>,
    #[serde(default)]
    num_likes: Option<i64>,
    #[serde(default)]
    thumbnail_images: Option<Vec<EpisodeImage>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EpisodeImage {
    size: String,
    url: String,
    width: Option<i32>,
    height: Option<i32>,
}

impl EpisodeImage {
    fn aspect_ratio(&self) -> Option<f64> {
        let (width, height) = (self.width?, self.height?);
        if height <= 0 {
            return None;
        }
        Some(f64::from(width) / f64::from(height))
    }
}

impl Episode {
    #[must_use]
    pub(crate) fn to_schapter(&self, access: Option<&EpisodeAccess>) -> SChapter {
        let needs_login = access.is_some_and(EpisodeAccess::needs_login);
        let is_locked = access.is_some_and(EpisodeAccess::is_locked);
        let lock = if needs_login {
            "➡️ "
        } else if is_locked {
            "🔒 "
        } else {
            ""
        };
        let mut memo = Map::new();
        if needs_login {
            memo.insert("login".to_owned(), Value::Bool(true));
        }
        let content_access = if is_locked {
            ContentAccess::Locked
        } else {
            ContentAccess::Open
        };
        let note = needs_login.then(|| "Login required".to_owned());
        SChapter {
            url: self.id.clone(),
            name: format!("{lock}{}", self.title),
            date_upload: self.date_published.map_or(0, |ts| ts.saturating_mul(1000)),
            memo,
            thumbnail: self.thumbnail(),
            number: self.part_number(),
            content_access,
            note,
            stats: ChapterStats {
                views: None,
                likes: self.num_likes,
            },
            ..SChapter::default()
        }
    }

    fn thumbnail(&self) -> Option<ChapterThumbnail> {
        let images = self.thumbnail_images.as_deref()?;
        let image = images.iter().find(|img| img.size == "medium")?;
        let aspect_ratio = images
            .iter()
            .find_map(EpisodeImage::aspect_ratio)
            .unwrap_or(1200.0 / 630.0);
        ChapterThumbnail::clamped(image.url.clone(), aspect_ratio)
    }

    fn part_number(&self) -> Option<String> {
        let caps = PART_REGEX.captures(&self.title)?;
        let chapter = caps.get(1)?.as_str();
        let part_char = caps.get(2)?.as_str().chars().next()?;
        let offset = u32::from(part_char).checked_sub(u32::from('①'))? + 1;
        Some(format!("{chapter}.{offset}"))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccessApiResponse {
    pub series_access: SeriesAccess,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesAccess {
    pub episode_accesses: Vec<EpisodeAccess>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EpisodeAccess {
    pub episode_id: String,
    has_access: bool,
    access_type: String,
}

impl EpisodeAccess {
    #[must_use]
    pub(crate) const fn is_locked(&self) -> bool {
        !self.has_access
    }

    #[must_use]
    pub(crate) fn needs_login(&self) -> bool {
        self.is_locked() && self.access_type == "memberOnlyFree"
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EpisodeDetailsApiResponse {
    pub episode: EpisodeDetails,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EpisodeDetails {
    #[serde(default)]
    pub content: Vec<EpisodeContent>,
    pub content_id: i32,
    #[serde(default)]
    pub access: Option<EpisodeAccess>,
}

impl EpisodeDetails {
    #[must_use]
    pub(crate) fn viewer_id(&self) -> Option<&str> {
        self.content
            .iter()
            .find(|item| item.r#type == "viewer")
            .and_then(|item| item.viewer_id.as_deref())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EpisodeContent {
    pub r#type: String,
    pub viewer_id: Option<String>,
    pub url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ViewerResponse {
    pub result: Vec<PageDto>,
    pub total_pages: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageDto {
    pub image_url: String,
    pub scramble: String,
    pub sort: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UserInfoApiResponse {
    pub user: Option<UserData>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UserData {
    pub id: String,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parse_ranking_prefers_highest_srcset_entry() {
        let value = json!({
            "className": "series-list mode-ranking",
            "children": [
                ["$", "div", "hash-a", {"nested": {"src": "https://a/low.jpg", "srcSet": "https://a/1x.jpg 1x, https://a/2x.jpg 2x", "alt": "Manga A"}}],
                ["$", "div", "hash-b", {"src": "https://b/only.jpg", "alt": "Manga B"}]
            ]
        });
        let mangas = parse_ranking(&value).unwrap();
        assert_eq!(mangas.len(), 2);
        assert_eq!(mangas.first().unwrap().url, "hash-a");
        assert_eq!(mangas.first().unwrap().title.as_deref(), Some("Manga A"));
        assert_eq!(
            mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://a/2x.jpg")
        );
        assert_eq!(mangas.get(1).unwrap().url, "hash-b");
        assert_eq!(
            mangas.get(1).unwrap().thumbnail_url.as_deref(),
            Some("https://b/only.jpg")
        );
    }

    #[test]
    fn series_summary_resolves_rich_description_and_fields() {
        let raw = json!({
            "id": "series-1",
            "name": "Test Series",
            "description": "[{\"children\":[{\"text\":\"Line 1 \"},{\"url\":\"https://ex.jp\",\"children\":[{\"text\":\"link\"}]}]},{\"children\":[{\"text\":\"Line 2\"}]}]",
            "author": [{"name": "Alice"}, {"name": "Bob"}],
            "images": [{"url": "https://ex.jp/cover.jpg"}],
            "tag": [{"name": "Action"}, {"name": "Drama"}],
            "isCompleted": true
        });
        let summary: SeriesSummary = serde_json::from_value(raw).unwrap();
        let manga = summary.into_smanga().unwrap();
        assert_eq!(manga.url, "series-1");
        assert_eq!(manga.title.as_deref(), Some("Test Series"));
        assert_eq!(manga.author.as_deref(), Some("Alice, Bob"));
        assert_eq!(manga.artist.as_deref(), Some("Alice, Bob"));
        assert_eq!(
            manga.description.as_deref(),
            Some("Line 1 [link](https://ex.jp)\nLine 2")
        );
        assert_eq!(manga.genre.as_deref(), Some("Action, Drama"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://ex.jp/cover.jpg")
        );
        assert_eq!(manga.status, STATUS_COMPLETED);
    }

    #[test]
    fn episode_to_schapter_applies_lock_prefixes_and_login_memo() {
        let ep = Episode {
            id: "ep-1".to_owned(),
            title: "Chapter 1".to_owned(),
            date_published: Some(1_700_000_000),
            num_likes: None,
            thumbnail_images: None,
        };
        let free = EpisodeAccess {
            episode_id: "ep-1".to_owned(),
            has_access: true,
            access_type: "free".to_owned(),
        };
        let locked = EpisodeAccess {
            episode_id: "ep-1".to_owned(),
            has_access: false,
            access_type: "paid".to_owned(),
        };
        let login = EpisodeAccess {
            episode_id: "ep-1".to_owned(),
            has_access: false,
            access_type: "memberOnlyFree".to_owned(),
        };

        let ch_free = ep.to_schapter(Some(&free));
        assert_eq!(ch_free.name, "Chapter 1");
        assert_eq!(ch_free.date_upload, 1_700_000_000_000);
        assert!(ch_free.memo.is_empty());

        let ch_locked = ep.to_schapter(Some(&locked));
        assert_eq!(ch_locked.name, "🔒 Chapter 1");
        assert!(ch_locked.memo.is_empty());

        let ch_login = ep.to_schapter(Some(&login));
        assert_eq!(ch_login.name, "➡️ Chapter 1");
        assert_eq!(ch_login.memo.get("login"), Some(&Value::Bool(true)));
    }
}
