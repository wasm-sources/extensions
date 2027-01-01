use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::date::parse_instant;

#[derive(Deserialize)]
pub(crate) struct RankingResponse {
    pub items: Vec<RankingItem>,
    pub pagination: Pagination,
}

#[derive(Deserialize)]
pub(crate) struct RankingItem {
    pub series: Item,
}

#[derive(Deserialize)]
pub(crate) struct SeriesResponse {
    pub items: Vec<Item>,
    pub pagination: Pagination,
}

#[derive(Deserialize)]
pub(crate) struct Item {
    code: String,
    name: String,
    thumbnail: Option<Thumbnail>,
}

impl Item {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.code.clone(),
            title: Some(self.name.clone()),
            thumbnail_url: self
                .thumbnail
                .as_ref()
                .and_then(|thumbnail| thumbnail.cdn_url.clone()),
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::default(),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Pagination {
    #[serde(rename = "currentPage", alias = "current_page")]
    current_page: i32,
    #[serde(rename = "totalPages", alias = "total_pages")]
    total_pages: i32,
}

impl Pagination {
    #[must_use]
    pub(crate) fn has_next_page(&self) -> bool {
        self.current_page < self.total_pages
    }
}

#[derive(Deserialize)]
pub(crate) struct Thumbnail {
    #[serde(rename = "cdn_url")]
    cdn_url: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct DetailsResponse {
    authors: Option<Vec<Author>>,
    code: String,
    genres: Option<Vec<Genre>>,
    #[serde(rename = "is_adult")]
    is_adult: Option<bool>,
    name: String,
    #[serde(rename = "next_update_schedule")]
    next_update_schedule: Option<String>,
    status: Option<String>,
    summary: Option<String>,
    thumbnail: Option<Thumbnail>,
    #[serde(rename = "update_interval")]
    update_interval: Option<String>,
}

impl DetailsResponse {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        let mut description = String::new();
        if let Some(summary) = &self.summary {
            description.push_str(summary);
        }
        if let Some(interval) = &self.update_interval {
            description.push_str("\n\n");
            description.push_str(interval);
        }
        if let Some(schedule) = &self.next_update_schedule {
            description.push_str("\n\n更新予定: ");
            description.push_str(schedule);
        }
        if self.is_adult == Some(true) {
            description.push_str("\n\n18+");
        }
        let status = match self.status.as_deref() {
            Some("ongoing") => 1,
            Some("completed") => 2,
            _ => 0,
        };
        SManga {
            url: self.code.clone(),
            title: Some(self.name.clone()),
            author: self.authors.as_ref().map(|authors| {
                authors
                    .iter()
                    .map(|author| author.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
            description: Some(description),
            genre: self.genres.as_ref().map(|genres| {
                genres
                    .iter()
                    .map(|genre| genre.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
            status,
            thumbnail_url: self
                .thumbnail
                .as_ref()
                .and_then(|thumbnail| thumbnail.cdn_url.clone()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::default(),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Author {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct Genre {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterResponse {
    pub items: Vec<ChapterItem>,
    pub pagination: Pagination,
}

#[derive(Deserialize)]
pub(crate) struct ChapterItem {
    #[serde(rename = "actual_price")]
    actual_price: Option<i32>,
    code: String,
    #[serde(
        rename = "episodeNumber",
        alias = "episode_number",
        alias = "volume_number"
    )]
    episode_number: Option<i32>,
    #[serde(rename = "has_trial_read_pages")]
    has_trial_read_pages: Option<bool>,
    #[serde(rename = "is_purchased")]
    is_purchased: Option<bool>,
    name: String,
    #[serde(rename = "publish_at")]
    publish_at: Option<String>,
}

impl ChapterItem {
    fn is_paid(&self) -> bool {
        self.is_purchased != Some(true) && self.actual_price != Some(0)
    }

    #[must_use]
    pub(crate) fn is_locked(&self) -> bool {
        self.is_paid() && self.has_trial_read_pages != Some(true)
    }

    #[must_use]
    pub(crate) fn is_preview(&self) -> bool {
        self.is_paid() && self.has_trial_read_pages == Some(true)
    }

    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "chapter numbers are small whole numbers, exact in f32"
    )]
    #[must_use]
    pub(crate) fn to_schapter(&self, series_code: &str, kind: &str) -> SChapter {
        let lock = if self.is_locked() { "🔒 " } else { "" };
        let preview = if self.is_preview() {
            "🔒 (Preview) "
        } else {
            ""
        };
        let mut memo = Map::new();
        memo.insert(
            "seriesCode".to_owned(),
            Value::String(series_code.to_owned()),
        );
        memo.insert("type".to_owned(), Value::String(kind.to_owned()));
        memo.insert("isPreview".to_owned(), Value::Bool(self.is_preview()));
        SChapter {
            url: self.code.clone(),
            name: format!("{lock}{preview}{}", self.name),
            chapter_number: self.episode_number.map_or(-1.0, |number| number as f32),
            date_upload: parse_instant(self.publish_at.as_deref()),
            scanlator: None,
            memo,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ViewerResponse {
    pub pages: Vec<ViewerPage>,
    #[serde(rename = "session_key")]
    pub session_key: String,
}

#[derive(Deserialize)]
pub(crate) struct ViewerPage {
    #[serde(rename = "image_url")]
    pub image_url: String,
    pub iv: String,
    #[serde(rename = "page_number")]
    pub page_number: i32,
}
