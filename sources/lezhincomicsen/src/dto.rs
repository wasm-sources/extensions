use std::sync::LazyLock;

use ext_common::api::{
    ChapterThumbnail, ContentAccess, ContentRating, ExtraInfo, MangaStats, ReadingMode, SChapter,
    SManga, STATUS_COMPLETED, STATUS_ONGOING, STATUS_UNKNOWN,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::chapter_number_string;
use regex::Regex;
use serde::Deserialize;
use url::Url;

const ALL_AGES: i32 = 1;
const FREE_LEEWAY_MS: i64 = 2 * 60 * 60 * 1_000;
const AUTHOR_ROLES: &[&str] = &["writer", "scripter", "original"];
const ARTIST_ROLES: &[&str] = &["writer", "painter"];

static EPISODE_NUMBER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:Episode )?(\d+)(?:화|\P{L}|$)").ok());

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListDto<T> {
    pub(crate) data: Vec<T>,
    #[serde(default)]
    pub(crate) has_next: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ContentDto {
    id: i64,
    alias: String,
    title: String,
    updated_at: i64,
    #[serde(default)]
    artists: Vec<ArtistDto>,
    #[serde(default)]
    contents_state: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    pub(crate) adult: bool,
}

impl ContentDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.alias.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(image_url(self.id, "images/tall", self.updated_at)),
            artist: painters(&self.artists),
            author: authors(&self.artists),
            status: parse_status(self.contents_state.as_deref()),
            genres: self.tags.clone(),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ArtistDto {
    pub(crate) name: String,
    pub(crate) role: String,
}

#[derive(Deserialize)]
pub(crate) struct ComicPageDto {
    content: ComicDto,
    #[serde(default)]
    episodes: Vec<EpisodeDto>,
}

impl ComicPageDto {
    pub(crate) fn to_smanga(&self, alias: &str) -> SManga {
        let content = &self.content;
        let mut description = MarkdownDescription::default();
        if let Some(schedule) = content.display.schedule.as_deref() {
            description.info(schedule);
        }
        if let Some(synopsis) = content.display.synopsis.as_deref() {
            description.description_text(synopsis);
        }
        let mut extra_info = Vec::new();
        if let Some(notice) = content
            .display
            .notice
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            extra_info.push(ExtraInfo {
                label: "Notice".to_owned(),
                value: notice.to_owned(),
            });
        }
        let publishers: Vec<String> = content
            .artists
            .iter()
            .filter(|artist| artist.role == "publisher")
            .map(|artist| artist.name.clone())
            .collect();
        if !publishers.is_empty() {
            extra_info.push(ExtraInfo {
                label: "Publisher".to_owned(),
                value: publishers.join(", "),
            });
        }
        if let Some(copyright) = content
            .metadata
            .as_ref()
            .and_then(|meta| meta.copyright.as_deref())
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            extra_info.push(ExtraInfo {
                label: "Copyright".to_owned(),
                value: copyright.to_owned(),
            });
        }
        let content_rating = if content.is_adult {
            ContentRating::Adults
        } else if content.rating > ALL_AGES {
            ContentRating::Teen
        } else {
            ContentRating::Everyone
        };
        let reading_mode = if content.properties.is_cross_view {
            ReadingMode::RightToLeft
        } else {
            ReadingMode::LongStrip
        };
        SManga {
            url: alias.to_owned(),
            title: Some(content.display.title.clone()),
            thumbnail_url: Some(image_url(content.id, "images/tall", content.updated_at)),
            banner: Some(image_url(content.id, "images/wide", content.updated_at)),
            artist: painters(&content.artists),
            author: authors(&content.artists),
            status: parse_status(Some(&content.state)),
            content_rating: Some(content_rating),
            description: description.build(),
            genres: content.properties.tags.clone(),
            extra_info,
            stats: MangaStats {
                views: content.properties.view_count,
                followers: content.properties.subscriptions,
                ..MangaStats::default()
            },
            reading_mode: Some(reading_mode),
            initialized: true,
            ..SManga::default()
        }
    }

    pub(crate) fn to_schapters(
        &self,
        alias: &str,
        signed_in: bool,
        show_locked: bool,
        now: i64,
    ) -> Vec<SChapter> {
        self.episodes
            .iter()
            .filter(|episode| show_locked || episode.is_free(now))
            .map(|episode| episode.to_schapter(alias, self.content.id, signed_in, now))
            .collect()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ComicDto {
    id: i64,
    updated_at: i64,
    state: String,
    #[serde(default = "default_all_ages", deserialize_with = "deserialize_rating")]
    rating: i32,
    #[serde(default)]
    is_adult: bool,
    #[serde(default)]
    artists: Vec<ArtistDto>,
    display: ComicDisplayDto,
    properties: ComicPropertiesDto,
    #[serde(default)]
    metadata: Option<ComicMetadataDto>,
}

const fn default_all_ages() -> i32 {
    ALL_AGES
}

fn deserialize_rating<'de, D>(deserializer: D) -> Result<i32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    match value {
        serde_json::Value::Number(num) => Ok(num
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .unwrap_or(ALL_AGES)),
        serde_json::Value::String(text) => Ok(text.parse::<i32>().unwrap_or(ALL_AGES)),
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Array(_)
        | serde_json::Value::Object(_) => Ok(ALL_AGES),
    }
}

#[derive(Deserialize)]
struct ComicDisplayDto {
    title: String,
    #[serde(default)]
    synopsis: Option<String>,
    #[serde(default)]
    schedule: Option<String>,
    #[serde(default)]
    notice: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ComicPropertiesDto {
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    view_count: Option<i64>,
    #[serde(default)]
    subscriptions: Option<i64>,
    #[serde(default)]
    is_cross_view: bool,
}

#[derive(Deserialize)]
struct ComicMetadataDto {
    #[serde(default)]
    copyright: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EpisodeDto {
    id: i64,
    #[serde(rename = "name")]
    key: String,
    coin: i32,
    updated_at: i64,
    published_at: i64,
    #[serde(default)]
    freed_at: Option<i64>,
    #[serde(default)]
    opened_at: Option<i64>,
    display: EpisodeDisplayDto,
    properties: EpisodePropertiesDto,
}

impl EpisodeDto {
    fn is_free(&self, now: i64) -> bool {
        self.coin == 0
            || self.display.kind == "p"
            || is_past(self.freed_at, now)
            || is_past(self.opened_at, now)
    }

    fn access(&self, signed_in: bool, now: i64) -> ContentAccess {
        if self.properties.expired {
            ContentAccess::Locked
        } else if is_past(self.opened_at, now) || (signed_in && self.is_free(now)) {
            ContentAccess::Open
        } else if self.is_free(now) || self.properties.not_for_sale {
            ContentAccess::Locked
        } else if let Some(unlock_at_ms) = self.freed_at {
            ContentAccess::Scheduled { unlock_at_ms }
        } else {
            ContentAccess::Locked
        }
    }

    fn to_schapter(&self, alias: &str, comic_id: i64, signed_in: bool, now: i64) -> SChapter {
        let parsed_number = (self.display.kind == "g")
            .then(|| self.key.parse::<f64>().ok().filter(|n| n.is_finite()))
            .flatten();
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter chapter_number is f32 matching upstream Double to Float"
        )]
        let chapter_number = parsed_number.map_or(-1.0_f32, |value| value as f32);
        let date_upload = self
            .freed_at
            .filter(|&value| is_past(Some(value), now))
            .unwrap_or(self.published_at);
        SChapter {
            url: format!("{alias}/{}", self.key),
            name: self.display.formatted_name(),
            chapter_number,
            date_upload,
            thumbnail: Some(ChapterThumbnail {
                url: image_url(
                    comic_id,
                    &format!("episodes/{}/images/cover", self.id),
                    self.updated_at,
                ),
                aspect_ratio: 0.75,
            }),
            number: parsed_number.map(chapter_number_string),
            content_access: self.access(signed_in, now),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EpisodePropertiesDto {
    #[serde(default)]
    expired: bool,
    #[serde(default)]
    not_for_sale: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EpisodeDisplayDto {
    display_name: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(rename = "type")]
    kind: String,
}

impl EpisodeDisplayDto {
    fn formatted_name(&self) -> String {
        let title = self.title.as_deref().map_or("", str::trim);
        if title.is_empty() {
            self.display_name.clone()
        } else if repeats_display_name(title, &self.display_name) {
            title.to_owned()
        } else {
            format!("{}: {title}", self.display_name)
        }
    }
}

fn repeats_display_name(title: &str, display_name: &str) -> bool {
    if display_name.chars().any(|ch| !ch.is_ascii_digit()) {
        return title.starts_with(display_name);
    }
    let Some(regex) = EPISODE_NUMBER.as_ref() else {
        return false;
    };
    let Some(captures) = regex.captures(title) else {
        return false;
    };
    let Some(found) = captures.get(1) else {
        return false;
    };
    found.as_str().trim_start_matches('0') == display_name.trim_start_matches('0')
}

#[derive(Deserialize)]
pub(crate) struct ViewerStateDto {
    pub(crate) episode: ViewerEpisodeDto,
    pub(crate) media: MediaDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ViewerEpisodeDto {
    pub(crate) id: i64,
    pub(crate) updated_at: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MediaDto {
    pub(crate) image_shuffle: bool,
    #[serde(default)]
    pub(crate) scroll_view: Vec<CutDto>,
    #[serde(default)]
    pub(crate) page_view: Vec<CutDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CutDto {
    pub(crate) path: String,
    #[serde(default)]
    pub(crate) cut_type: Option<String>,
    #[serde(default)]
    pub(crate) is_gif: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PermissionDto {
    pub(crate) is_collected: bool,
}

#[derive(Clone, Deserialize)]
pub(crate) struct SignedUrlDto {
    #[serde(rename = "Policy")]
    pub(crate) policy: String,
    #[serde(rename = "Signature")]
    pub(crate) signature: String,
    #[serde(rename = "Key-Pair-Id")]
    pub(crate) key_pair_id: String,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GenreDto {
    pub(crate) id: String,
    pub(crate) label: String,
    #[serde(default)]
    pub(crate) is_adult: bool,
}

#[derive(Deserialize)]
pub(crate) struct ErrorDto {
    pub(crate) code: i32,
    pub(crate) description: String,
}

fn parse_status(state: Option<&str>) -> i32 {
    match state {
        Some("scheduled") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        _ => STATUS_UNKNOWN,
    }
}

fn authors(artists: &[ArtistDto]) -> Option<String> {
    join_roles(artists, AUTHOR_ROLES)
}

fn painters(artists: &[ArtistDto]) -> Option<String> {
    join_roles(artists, ARTIST_ROLES)
}

fn join_roles(artists: &[ArtistDto], roles: &[&str]) -> Option<String> {
    let joined = artists
        .iter()
        .filter(|artist| roles.contains(&artist.role.as_str()))
        .map(|artist| artist.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    (!joined.is_empty()).then_some(joined)
}

fn image_url(comic_id: i64, path: &str, updated_at: i64) -> String {
    let base = format!("https://ccdn.lezhin.com/v2/comics/{comic_id}/{path}.webp");
    if let Ok(mut url) = Url::parse(&base) {
        url.query_pairs_mut()
            .append_pair("updated", &updated_at.to_string());
        url.into()
    } else {
        format!("{base}?updated={updated_at}")
    }
}

fn is_past(timestamp: Option<i64>, now: i64) -> bool {
    timestamp.is_some_and(|value| value < now.saturating_add(FREE_LEEWAY_MS))
}
