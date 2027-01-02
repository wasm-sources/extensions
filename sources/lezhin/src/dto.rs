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
    #[serde(rename = "type")]
    kind: String,
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct Content {
    id: i64,
    alias: String,
    pub title: String,
    pub episodes: Vec<ContentEpisode>,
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
    #[serde(rename = "isAdult", default)]
    is_adult: bool,
    pub alias: String,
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
            title: Some(self.title.trim().to_owned()),
            author: self.creators.clone(),
            thumbnail_url: cover(&self.thumbnails),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            memo,
            ..SManga::default()
        }
    }
}

impl Content {
    pub(crate) fn to_smanga(&self, previous_memo: &Map<String, Value>, schedule: &str) -> SManga {
        let mut memo = previous_memo.clone();
        memo.insert(MEMO_ID.to_owned(), Value::from(self.id));
        let mut genres = Vec::new();
        let mut days = Vec::new();
        for tag in &self.tags {
            if tag.kind.contains("SCHEDULE") {
                days.push(tag.name.clone());
            } else if tag.kind != "FREETIME" && !genres.contains(&tag.name) {
                genres.push(tag.name.clone());
            }
        }
        let extra_info = joined(days.into_iter())
            .map(|value| ext_common::api::ExtraInfo {
                label: schedule.to_owned(),
                value,
            })
            .into_iter()
            .collect();
        let banner = self
            .thumbnails
            .iter()
            .find(|thumbnail| thumbnail.kind == "DETAIL")
            .map(|thumbnail| thumbnail.image_path.clone());
        SManga {
            url: self.alias.clone(),
            title: Some(self.title.trim().to_owned()),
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
            genre: None,
            extra_info,
            initialized: true,
            genres,
            banner,
            content_rating: (self.is_adult || self.episodes.iter().any(|ep| ep.is_adult))
                .then_some(ContentRating::Adults),
            reading_mode: (self.kind.as_deref() == Some("COMIC") && !self.is_epub)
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

    pub(crate) fn to_schapter(
        &self,
        content_alias: &str,
        content_title: &str,
        unlocked: bool,
    ) -> SChapter {
        let name = [
            self.title.trim(),
            self.sub_title.as_deref().unwrap_or_default().trim(),
        ]
        .into_iter()
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>()
        .join(" - ");
        let label = self.title.trim();
        let label = label
            .strip_prefix(content_title.trim())
            .unwrap_or(label)
            .trim();
        let number = episode_number(label);
        let chapter_number = number
            .as_deref()
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| {
                if name.chars().any(char::is_numeric) {
                    -2.0
                } else {
                    -1.0
                }
            });
        let thumbnail = self
            .thumbnails
            .iter()
            .find(|thumbnail| thumbnail.kind == "COMMON")
            .and_then(|thumbnail| ChapterThumbnail::clamped(&thumbnail.image_path, 460.0 / 280.0));
        let content_access = if !self.is_login && !self.is_paid() {
            ContentAccess::Open
        } else if unlocked {
            ContentAccess::Unlocked
        } else {
            ContentAccess::Locked
        };
        SChapter {
            url: format!("{content_alias}/{}", self.alias),
            name,
            number,
            chapter_number,
            date_upload: self.opened_at,
            thumbnail,
            content_access,
            ..SChapter::default()
        }
    }
}

fn episode_number(label: &str) -> Option<String> {
    let label = label.strip_prefix(['(', '（', '【']).unwrap_or(label);
    let label = ["CAP", "Ép.", "ตอนที่", "제", "第", "Vol."]
        .iter()
        .find_map(|prefix| label.strip_prefix(prefix))
        .unwrap_or(label)
        .trim();
    let end = label
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(label.len());
    let suffix = label.get(end..)?.trim_start();
    if !suffix.is_empty()
        && !suffix.starts_with(['화', '話', '巻', '<', '(', '（', ')', '）', '【', ':'])
        && suffix
            .strip_prefix('-')
            .and_then(|v| v.trim().chars().next())
            .is_none_or(|v| v.is_ascii_digit())
    {
        return None;
    }
    label
        .get(..end)?
        .parse()
        .ok()
        .map(ext_common::metadata::chapter_number_string)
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
            is_adult: false,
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
    fn paid_episodes_keep_their_title_and_access_state() {
        let mut item = episode(30, None, None);
        item.title = "Series CAP 4.5".into();
        let locked = item.to_schapter("series", "Series", false);
        assert_eq!(locked.number.as_deref(), Some("4.5"));
        assert_eq!(locked.name, "Series CAP 4.5");
        assert!(matches!(locked.content_access, ContentAccess::Locked));
        assert!(matches!(
            item.to_schapter("series", "Series", true).content_access,
            ContentAccess::Unlocked
        ));
        assert_eq!(episode_number("SS1"), None);
        assert_eq!(episode_number("ตอนที่ 1").as_deref(), Some("1"));
    }

    #[test]
    fn chapter_url_and_name() {
        let chapter = episode(30, None, Some("NONE")).to_schapter("dad_2000382", "", false);
        assert_eq!(chapter.url, "dad_2000382/n1");
        assert_eq!(chapter.name, "Pause");
        assert_eq!(chapter.date_upload, 1_700_000_000_000);

        let mut chapter = episode(0, None, Some("NONE"));
        chapter.sub_title = Some("Special".to_owned());
        assert_eq!(
            chapter.to_schapter("a", "", false).name,
            "Pause - Special",
            "free chapters carry the subtitle"
        );
    }
}
