use ext_common::api::{
    ChapterThumbnail, ContentAccess, ContentRating, MangaStats, ReadingMode, SChapter, SManga,
    UpdateStrategy,
};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::markdown::escape_markdown;

pub(crate) const MEMO_ID: &str = "id";

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
pub(crate) struct ApiResult<T> {
    pub data: T,
}

#[derive(Deserialize)]
pub(crate) struct Thumbnail {
    #[serde(rename = "imagePath")]
    image_path: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
pub(crate) struct ListItem {
    id: i64,
    alias: String,
    title: String,
    creators: Option<String>,
    #[serde(default)]
    thumbnails: Vec<Thumbnail>,
}

#[derive(Deserialize)]
pub(crate) struct Creator {
    name: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
pub(crate) struct Tag {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct Content {
    id: i64,
    alias: String,
    title: String,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(rename = "isEpub", default)]
    is_epub: bool,
    #[serde(rename = "isAdult", default)]
    is_adult: bool,
    #[serde(default)]
    creators: Vec<Creator>,
    #[serde(default)]
    tags: Vec<Tag>,
    synopsis: Option<String>,
    status: String,
    #[serde(rename = "viewCount", default)]
    view_count: Option<i64>,
    #[serde(rename = "favoriteCount", default)]
    favorite_count: Option<i64>,
    #[serde(default)]
    thumbnails: Vec<Thumbnail>,
}

#[derive(Deserialize)]
pub(crate) struct Search {
    pub contents: Vec<ListItem>,
    #[serde(rename = "hasNext")]
    pub has_next: bool,
    #[serde(rename = "nextPagination")]
    pub next_pagination: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesPageContent {
    pub episodes: Vec<ContentEpisode>,
}

#[derive(Deserialize)]
pub(crate) struct ContentEpisode {
    alias: String,
    title: String,
    #[serde(rename = "subTitle")]
    sub_title: Option<String>,
    #[serde(rename = "openedAt")]
    opened_at: i64,
    #[serde(rename = "isLogin", default)]
    is_login: bool,
    #[serde(rename = "possessionCoin")]
    possession_coin: i32,
    #[serde(rename = "eventPossessionCoin")]
    event_possession_coin: Option<i32>,
    #[serde(rename = "purchaseStatus")]
    purchase_status: Option<String>,
    #[serde(default)]
    thumbnails: Vec<Thumbnail>,
}

#[derive(Deserialize)]
pub(crate) struct EpisodeData {
    #[serde(default)]
    pub result: Option<Episode>,
    #[serde(default)]
    pub error: Option<EpisodeError>,
}

#[derive(Deserialize)]
pub(crate) struct EpisodeError {
    pub code: String,
}

#[derive(Deserialize)]
pub(crate) struct Episode {
    pub images: Vec<Image>,
}

#[derive(serde::Serialize)]
pub(crate) struct DetailsBody<'a> {
    #[serde(rename = "contentsIds")]
    pub ids: &'a str,
    #[serde(rename = "contentsThumbnailType")]
    pub thumbnail_type: &'a str,
    #[serde(rename = "contentsType")]
    pub content_type: &'a str,
}

#[derive(Deserialize)]
pub(crate) struct Image {
    #[serde(rename = "imagePath")]
    pub path: String,
}

fn cover(thumbnails: &[Thumbnail]) -> Option<String> {
    thumbnails
        .iter()
        .find(|thumbnail| thumbnail.kind == "MAIN")
        .or_else(|| {
            thumbnails
                .iter()
                .find(|thumbnail| thumbnail.kind == "VERTICAL")
        })
        .map(|thumbnail| thumbnail.image_path.clone())
}

fn joined(names: impl Iterator<Item = String>) -> Option<String> {
    let joined = names.collect::<Vec<_>>().join(", ");
    (!joined.is_empty()).then_some(joined)
}

impl ListItem {
    pub(crate) fn to_smanga(&self) -> SManga {
        let mut memo = Map::new();
        memo.insert(MEMO_ID.to_owned(), Value::from(self.id));
        SManga {
            url: self.alias.clone(),
            title: Some(self.title.clone()),
            author: self.creators.clone(),
            thumbnail_url: cover(&self.thumbnails),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            memo,
            ..SManga::default()
        }
    }
}

impl Content {
    pub(crate) fn to_smanga(&self, previous_memo: &Map<String, Value>) -> SManga {
        let mut memo = previous_memo.clone();
        memo.insert(MEMO_ID.to_owned(), Value::from(self.id));
        let genres: Vec<String> = self.tags.iter().map(|tag| tag.name.clone()).collect();
        let banner = self
            .thumbnails
            .iter()
            .find(|thumbnail| thumbnail.kind == "DETAIL")
            .map(|thumbnail| thumbnail.image_path.clone());
        SManga {
            url: self.alias.clone(),
            title: Some(self.title.clone()),
            author: joined(
                self.creators
                    .iter()
                    .filter(|creator| creator.kind != "ARTIST")
                    .map(|creator| creator.name.clone()),
            ),
            artist: joined(
                self.creators
                    .iter()
                    .filter(|creator| creator.kind == "ARTIST")
                    .map(|creator| creator.name.clone()),
            ),
            description: self.synopsis.as_deref().and_then(description),
            genre: joined(genres.iter().cloned()),
            genres,
            banner,
            content_rating: self.is_adult.then_some(ContentRating::Adults),
            reading_mode: (self.kind.as_deref() == Some("WEBTOON") && !self.is_epub)
                .then_some(ReadingMode::LongStrip),
            stats: MangaStats {
                views: self.view_count,
                likes: None,
                followers: self.favorite_count,
            },
            status: match self.status.as_str() {
                "SCHEDULED" => STATUS_ONGOING,
                "COMPLETED" => STATUS_COMPLETED,
                "PAUSED" => STATUS_ON_HIATUS,
                _ => STATUS_UNKNOWN,
            },
            thumbnail_url: cover(&self.thumbnails),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            memo,
            ..SManga::default()
        }
    }
}

fn description(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| escape_markdown(trimmed))
}

impl ContentEpisode {
    pub(crate) fn is_paid(&self) -> bool {
        let coins = self.event_possession_coin.unwrap_or(self.possession_coin);
        coins > 0
            && self
                .purchase_status
                .as_deref()
                .is_none_or(|status| status == "NONE")
    }

    pub(crate) fn to_schapter(&self, content_alias: &str) -> SChapter {
        let mut name = String::new();
        if self.is_paid() {
            name.push_str("🔒 ");
        }
        name.push_str(&self.title);
        if let Some(subtitle) = self.sub_title.as_deref()
            && !subtitle.is_empty()
        {
            name.push_str(" - ");
            name.push_str(subtitle);
        }
        let thumbnail = self
            .thumbnails
            .iter()
            .find(|thumbnail| thumbnail.kind == "COMMON")
            .and_then(|thumbnail| ChapterThumbnail::clamped(&thumbnail.image_path, 460.0 / 280.0));
        let content_access = if !self.is_login && !self.is_paid() {
            ContentAccess::Open
        } else {
            ContentAccess::Locked
        };
        SChapter {
            url: format!("{content_alias}/{}", self.alias),
            name,
            date_upload: self.opened_at,
            thumbnail,
            content_access,
            ..SChapter::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(possession: i32, event: Option<i32>, status: Option<&str>) -> ContentEpisode {
        ContentEpisode {
            alias: "n1".to_owned(),
            title: "Pause".to_owned(),
            sub_title: Some(String::new()),
            opened_at: 1_700_000_000_000,
            is_login: false,
            possession_coin: possession,
            event_possession_coin: event,
            purchase_status: status.map(str::to_owned),
            thumbnails: Vec::new(),
        }
    }

    #[test]
    fn paid_needs_coins_and_no_purchase() {
        assert!(!episode(0, None, Some("NONE")).is_paid());
        assert!(episode(30, None, Some("NONE")).is_paid());
        assert!(episode(30, Some(23), None).is_paid());
        assert!(!episode(30, None, Some("PURCHASED")).is_paid());
    }

    #[test]
    fn chapter_url_and_name() {
        let chapter = episode(30, None, Some("NONE")).to_schapter("dad_2000382");
        assert_eq!(chapter.url, "dad_2000382/n1");
        assert_eq!(chapter.name, "🔒 Pause");
        assert_eq!(chapter.date_upload, 1_700_000_000_000);

        let mut chapter = episode(0, None, Some("NONE"));
        chapter.sub_title = Some("Special".to_owned());
        assert_eq!(
            chapter.to_schapter("a").name,
            "Pause - Special",
            "free chapters carry the subtitle"
        );
    }
}
