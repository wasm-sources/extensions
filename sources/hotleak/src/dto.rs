use chrono::NaiveDateTime;
use ext_common::api::{ChapterStats, ChapterThumbnail, SChapter};
use serde::Deserialize;
use serde_json::{Map, Value};

pub(crate) const MEMO_CREATOR: &str = "creator";
pub(crate) const MEMO_KIND: &str = "kind";
pub(crate) const MEMO_IMAGE: &str = "image";
pub(crate) const MEMO_THUMB: &str = "thumb";
pub(crate) const MEMO_DEPTH: &str = "depth";
pub(crate) const MEMO_VIDEOS: &str = "videos";

const KIND_PHOTO: &str = "photo";
pub(crate) const KIND_VIDEO: &str = "video";
const TYPE_VIDEO: i32 = 1;
const VIDEO_ASPECT: f64 = 16.0 / 9.0;

#[derive(Deserialize)]
pub(crate) struct MediaDto {
    #[serde(rename = "get_id")]
    pub(crate) id: i64,
    #[serde(default, rename = "type")]
    media_type: i32,
    published_date: Option<String>,
    #[serde(default, rename = "count_views")]
    views: i64,
    thumbnail: Option<String>,
    player: Option<String>,
}

impl MediaDto {
    pub(crate) const fn is_video(&self) -> bool {
        self.media_type == TYPE_VIDEO
    }

    pub(crate) fn to_chapter(&self, creator: &str, depth: i32, include_videos: bool) -> SChapter {
        let is_video = self.is_video();
        let label = if is_video { "Video" } else { "Photo" };
        let name = self.published_date.as_deref().map_or_else(
            || format!("{label} #{}", self.id),
            |date| {
                let prefix: String = date.chars().take(16).collect();
                format!("{label} · {prefix}")
            },
        );
        let date_upload = self
            .published_date
            .as_deref()
            .and_then(parse_utc_datetime)
            .unwrap_or(0);
        let thumbnail = self.thumbnail.as_ref().map(|url| ChapterThumbnail {
            url: url.clone(),
            aspect_ratio: if is_video { VIDEO_ASPECT } else { 1.0 },
        });
        let stats = if self.views > 0 {
            ChapterStats {
                views: Some(self.views),
                ..Default::default()
            }
        } else {
            ChapterStats::default()
        };
        let mut memo = Map::new();
        memo.insert(MEMO_CREATOR.to_owned(), Value::String(creator.to_owned()));
        memo.insert(
            MEMO_KIND.to_owned(),
            Value::String(if is_video { KIND_VIDEO } else { KIND_PHOTO }.to_owned()),
        );
        memo.insert(MEMO_DEPTH.to_owned(), Value::from(depth));
        memo.insert(
            MEMO_VIDEOS.to_owned(),
            Value::from(i32::from(include_videos)),
        );
        if let Some(player) = &self.player {
            memo.insert(MEMO_IMAGE.to_owned(), Value::String(player.clone()));
            if let Some(thumb) = &self.thumbnail {
                memo.insert(MEMO_THUMB.to_owned(), Value::String(thumb.clone()));
            }
        }
        SChapter {
            url: self.id.to_string(),
            name,
            chapter_number: -2.0,
            number: None,
            date_upload,
            thumbnail,
            note: is_video.then(|| "Video · open in WebView to watch".to_owned()),
            stats,
            memo,
            ..Default::default()
        }
    }
}

pub(crate) fn memo_str<'a>(chapter: &'a SChapter, key: &str) -> Option<&'a str> {
    chapter.memo.get(key)?.as_str()
}

pub(crate) fn memo_i32(chapter: &SChapter, key: &str) -> Option<i32> {
    let val = chapter.memo.get(key)?;
    if let Some(num) = val.as_i64() {
        return i32::try_from(num).ok();
    }
    val.as_str()?.parse().ok()
}

pub(crate) fn is_video_post(chapter: &SChapter) -> bool {
    memo_str(chapter, MEMO_KIND) == Some(KIND_VIDEO)
}

fn parse_utc_datetime(raw: &str) -> Option<i64> {
    NaiveDateTime::parse_from_str(raw.trim(), "%Y-%m-%d %H:%M:%S")
        .ok()
        .map(|dt| dt.and_utc().timestamp_millis())
}
