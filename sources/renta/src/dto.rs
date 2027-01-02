use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    ChapterThumbnail, ContentAccess, ContentRating, ExtraInfo, ReadingMode, SChapter, SManga,
    STATUS_COMPLETED, STATUS_ONGOING, STATUS_UNKNOWN, UpdateStrategy,
};
use ext_common::markdown::html_to_markdown;
use ext_common::metadata::{chapter_number_string, rating_from_scale};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

const BASE_URL: &str = "https://tw.myrenta.com";
const COMICS: &str = "漫畫";
const VERTICAL_TYPE: i32 = 5;
const TAIPEI_OFFSET_SECS: i32 = 8 * 3600;
pub(crate) const AGES: [i32; 2] = [0, 1];
pub(crate) const DEFAULT_FIELDS: [&str; 6] = [
    "sid",
    "tid",
    "name",
    "author",
    "instalment_status",
    "is_adult",
];

static VOLUME_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:第|vol\.)(\d+)").ok());
static EPISODE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"第(\d+(?:\.\d+)?)話").ok());

#[derive(Serialize)]
pub(crate) struct SearchRequest {
    pub(crate) page: i32,
    pub(crate) sort: Vec<BTreeMap<&'static str, &'static str>>,
    #[serde(rename = "price_status")]
    pub(crate) prices: Vec<String>,
    #[serde(rename = "query_string", skip_serializing_if = "String::is_empty")]
    pub(crate) query: String,
    #[serde(rename = "instalment_status", skip_serializing_if = "Vec::is_empty")]
    pub(crate) statuses: Vec<String>,
    #[serde(rename = "category_name", skip_serializing_if = "Vec::is_empty")]
    pub(crate) categories: Vec<String>,
    #[serde(rename = "brand_name", skip_serializing_if = "String::is_empty")]
    pub(crate) publisher: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) tags: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) name: String,
    pub(crate) adult: Vec<i32>,
    #[serde(rename = "category_group")]
    pub(crate) group: &'static str,
    pub(crate) fields: Vec<&'static str>,
}

impl SearchRequest {
    pub(crate) fn browse(
        page: i32,
        sort: (&'static str, &'static str),
        prices: Vec<String>,
    ) -> Self {
        let mut sort_map = BTreeMap::new();
        sort_map.insert(sort.0, sort.1);
        Self {
            page,
            sort: vec![sort_map],
            prices,
            query: String::new(),
            statuses: Vec::new(),
            categories: Vec::new(),
            publisher: String::new(),
            tags: Vec::new(),
            name: String::new(),
            adult: AGES.to_vec(),
            group: COMICS,
            fields: DEFAULT_FIELDS.to_vec(),
        }
    }
}

#[derive(Serialize)]
pub(crate) struct FilterRequest {
    pub(crate) aggregations: Vec<&'static str>,
    #[serde(rename = "aggregation_brand_name_size")]
    pub(crate) publisher_count: i32,
    #[serde(rename = "aggregation_tags_size")]
    pub(crate) tag_count: i32,
    pub(crate) adult: Vec<i32>,
    #[serde(rename = "category_group")]
    pub(crate) group: &'static str,
}

impl FilterRequest {
    pub(crate) fn new(aggregations: Vec<&'static str>) -> Self {
        Self {
            aggregations,
            publisher_count: 2000,
            tag_count: 2000,
            adult: AGES.to_vec(),
            group: COMICS,
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct SearchResponse {
    total_hits: i32,
    from: i32,
    pub(crate) records: Vec<SearchRecord>,
}

impl SearchResponse {
    pub(crate) fn has_next_page(&self) -> bool {
        let count = i32::try_from(self.records.len()).unwrap_or(i32::MAX);
        self.from.saturating_add(count) < self.total_hits
    }
}

#[derive(Deserialize)]
pub(crate) struct SearchRecord {
    sid: String,
    tid: String,
    name: String,
    author: Vec<String>,
    #[serde(rename = "instalment_status")]
    status: Option<String>,
    is_adult: String,
}

impl SearchRecord {
    pub(crate) fn into_smanga(self, cover_url: &str) -> SManga {
        let author = self.author.join(", ");
        SManga {
            url: self.sid,
            title: Some(self.name),
            thumbnail_url: Some(format!("{cover_url}/{}.jpg", self.tid)),
            author: (!author.is_empty()).then_some(author),
            status: parse_status(self.status.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            content_rating: parse_content_rating(&self.is_adult),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct FilterResponse {
    pub(crate) aggregations: Vec<Aggregation>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Aggregation {
    pub(crate) field: String,
    buckets: Vec<Bucket>,
}

impl Aggregation {
    pub(crate) fn options(&self) -> Vec<String> {
        self.buckets
            .iter()
            .map(|bucket| bucket.key.clone())
            .collect()
    }
}

#[derive(Clone, Deserialize)]
struct Bucket {
    key: String,
}

#[derive(Deserialize)]
pub(crate) struct SeriesInfo {
    sid: String,
    name: String,
    name_alias: Option<String>,
    author: Vec<String>,
    #[serde(rename = "brand_name")]
    publisher: Option<String>,
    #[serde(rename = "category_name")]
    category: String,
    tags: Vec<String>,
    #[serde(rename = "instalment_status")]
    status: Option<String>,
    is_adult: String,
    type_id: i32,
    star: Option<f64>,
    #[serde(rename = "comment_count")]
    review_count: String,
    #[serde(rename = "next_update_date")]
    next_update: Option<String>,
}

impl SeriesInfo {
    pub(crate) fn into_smanga(self, thumbnail_url: String, synopsis: Option<&str>) -> SManga {
        let author = self.author.join(", ");
        let alt_titles = self.name_alias.into_iter().collect();
        let original_language = self
            .tags
            .iter()
            .any(|tag| tag == "韓漫")
            .then(|| "ko".to_owned());
        let votes = self.review_count.parse::<i32>().ok().filter(|&v| v > 0);
        let rating = match (self.star, votes) {
            (Some(score), Some(count)) => rating_from_scale(score, 5.0, Some(count)),
            _ => None,
        };
        let description = synopsis
            .map(|html| html_to_markdown(html, BASE_URL, false))
            .filter(|text| !text.is_empty());
        let mut genres = vec![self.category];
        genres.extend(self.tags);
        let mut extra_info = Vec::new();
        if let Some(publisher) = self.publisher.filter(|s| !s.is_empty()) {
            extra_info.push(ExtraInfo {
                label: "出版社".to_owned(),
                value: publisher,
            });
        }
        if let Some(next_update) = self.next_update.filter(|s| !s.is_empty()) {
            extra_info.push(ExtraInfo {
                label: "下次更新日".to_owned(),
                value: next_update,
            });
        }
        let reading_mode = (self.type_id == VERTICAL_TYPE).then_some(ReadingMode::LongStrip);
        SManga {
            url: self.sid,
            title: Some(self.name),
            thumbnail_url: Some(thumbnail_url),
            author: (!author.is_empty()).then_some(author),
            description,
            status: parse_status(self.status.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            alt_titles,
            original_language,
            content_rating: parse_content_rating(&self.is_adult),
            rating,
            genres,
            extra_info,
            reading_mode,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct VolumeList {
    #[serde(rename = "itemTitles")]
    pub(crate) volumes: Vec<Volume>,
}

#[derive(Deserialize)]
pub(crate) struct Volume {
    pub(crate) id: String,
    name: String,
    #[serde(rename = "vol_label")]
    label: Option<String>,
    #[serde(rename = "vol_no")]
    position: String,
    pub(crate) detail: Option<String>,
    start: Option<String>,
    sample: String,
    status: String,
    #[serde(rename = "provide_free_reading")]
    is_free: bool,
    #[serde(rename = "is_free")]
    is_campaign_free: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    Free,
    Owned,
    Sample,
    None,
}

impl Access {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Free => "FREE",
            Self::Owned => "OWNED",
            Self::Sample => "SAMPLE",
            Self::None => "NONE",
        }
    }

    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw {
            "FREE" => Some(Self::Free),
            "OWNED" => Some(Self::Owned),
            "SAMPLE" => Some(Self::Sample),
            "NONE" => Some(Self::None),
            _ => None,
        }
    }
}

impl Volume {
    pub(crate) fn is_discontinued(&self) -> bool {
        self.status == "1"
    }

    pub(crate) fn to_schapter(&self, cover_url: &str, is_owned: bool) -> SChapter {
        let access = if self.is_free || self.is_campaign_free {
            Access::Free
        } else if is_owned {
            Access::Owned
        } else if self.sample == "1" {
            Access::Sample
        } else {
            Access::None
        };
        let volume = self.label.as_deref().and_then(parse_volume_number);
        let episode = self
            .label
            .as_deref()
            .and_then(|label| EPISODE_RE.as_ref()?.captures(label));
        let parsed_number: Option<f64> = if let Some(vol) = volume {
            Some(f64::from(vol))
        } else if let Some(caps) = episode {
            let full = caps.get(0);
            if full.is_some_and(|m| m.start() > 0) {
                self.position.parse::<f64>().ok()
            } else {
                caps.get(1).and_then(|m| m.as_str().parse::<f64>().ok())
            }
        } else {
            None
        };
        let (chapter_number, number) = match parsed_number {
            Some(num) => {
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    reason = "SChapter chapter_number is f32"
                )]
                let as_f32 = num as f32;
                (as_f32, Some(chapter_number_string(num)))
            }
            None => (-2.0, None),
        };
        let date_upload = self.start.as_deref().map_or(0, parse_taipei_date);
        let content_access = match access {
            Access::Free => ContentAccess::Open,
            Access::Owned => ContentAccess::Unlocked,
            Access::Sample | Access::None => ContentAccess::Locked,
        };
        let note = (access == Access::Sample).then(|| "試閱".to_owned());
        let mut memo = Map::new();
        memo.insert(
            "access".to_owned(),
            Value::String(access.as_str().to_owned()),
        );
        SChapter {
            url: self.id.clone(),
            name: self.label.clone().unwrap_or_else(|| self.name.clone()),
            chapter_number,
            date_upload,
            memo,
            thumbnail: ChapterThumbnail::clamped(format!("{cover_url}/{}.jpg", self.id), 0.7),
            volume: volume.map(|v| v.to_string()),
            number,
            content_access,
            note,
            ..SChapter::default()
        }
    }
}

fn parse_volume_number(label: &str) -> Option<i32> {
    let caps = VOLUME_RE.as_ref()?.captures(label)?;
    let full = caps.get(0)?;
    if full.as_str().starts_with('第') {
        let rest = label.get(full.end()..)?;
        if !rest.starts_with('冊') {
            return None;
        }
    }
    caps.get(1)?.as_str().parse().ok()
}

fn parse_taipei_date(raw: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d") else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(TAIPEI_OFFSET_SECS) else {
        return 0;
    };
    offset
        .from_local_datetime(&naive)
        .single()
        .map_or(0, |dt| dt.timestamp_millis())
}

#[derive(Deserialize)]
pub(crate) struct PriceResult {
    data: Vec<VolumePrice>,
}

impl PriceResult {
    pub(crate) fn owned_ids(&self) -> HashSet<String> {
        self.data
            .iter()
            .filter(|vp| vp.is_owned())
            .map(|vp| vp.title_id.to_string())
            .collect()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VolumePrice {
    #[serde(rename = "title_id")]
    title_id: i32,
    rental_info: RentalInfo,
}

impl VolumePrice {
    fn is_owned(&self) -> bool {
        self.rental_info.status == 1 || self.rental_info.status == 3
    }
}

#[derive(Deserialize)]
struct RentalInfo {
    status: i32,
}

#[derive(Deserialize)]
pub(crate) struct ItemList {
    pub(crate) items: Vec<ListedItem>,
}

#[derive(Deserialize)]
pub(crate) struct ListedItem {
    sid: i32,
    tid: i32,
    name: String,
    author: Option<String>,
    pub(crate) rank: Option<i32>,
}

impl ListedItem {
    pub(crate) fn into_smanga(self, cover_url: &str) -> SManga {
        SManga {
            url: self.sid.to_string(),
            title: Some(self.name),
            thumbnail_url: Some(format!("{cover_url}/{}.jpg", self.tid)),
            author: self.author,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccessToken {
    pub(crate) access_token: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Manifest {
    pub(crate) pages: Vec<ManifestPage>,
}

#[derive(Deserialize)]
pub(crate) struct ManifestPage {
    pub(crate) src: String,
}

fn parse_status(status: Option<&str>) -> i32 {
    match status {
        Some("連載中") => STATUS_ONGOING,
        Some("已完結") => STATUS_COMPLETED,
        _ => STATUS_UNKNOWN,
    }
}

fn parse_content_rating(is_adult: &str) -> Option<ContentRating> {
    (is_adult == "1").then_some(ContentRating::Adults)
}
