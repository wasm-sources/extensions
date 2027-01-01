mod flight;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::flight::extract;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://j-novel.club";
const HIDE_LOCKED_PREF: &str = "hide_locked";

const SORT_LABELS: &[&str] = &["Newest", "Oldest", "A-Z", "Z-A"];
const SORT_VALUES: &[&str] = &["", "old", "asc", "desc"];
const LABEL_LABELS: &[&str] = &[
    "All Labels",
    "J-Novel Club",
    "J-Novel Heart",
    "J-Novel Pulp",
    "J-Novel Knight",
];
const LABEL_VALUES: &[&str] = &["", "club", "heart", "pulp", "knight"];
const STATUS_LABELS: &[&str] = &["Show All", "Ongoing", "Complete", "On Hiatus"];
const STATUS_VALUES: &[&str] = &["", "ongoing", "complete", "inactive"];
const RENTAL_LABELS: &[&str] = &["Show All", "Available", "Unavailable"];
const RENTAL_VALUES: &[&str] = &["", "available", "unavailable"];

#[derive(Deserialize)]
struct SeriesResponse {
    #[serde(rename = "seriesList")]
    series_list: SeriesList,
}

#[derive(Deserialize)]
struct SeriesList {
    #[serde(default)]
    series: Vec<SeriesItem>,
    #[serde(rename = "nextPageToken")]
    next_page_token: String,
}

impl SeriesList {
    fn has_next_page(&self) -> bool {
        !self.next_page_token.is_empty()
    }
}

#[derive(Deserialize)]
struct SeriesItem {
    slug: String,
    title: String,
    cover: Option<Cover>,
}

impl SeriesItem {
    fn to_s_manga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .cover
                .as_ref()
                .and_then(|cover| cover.cover_url.as_deref())
                .and_then(thumbnail_url),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct Cover {
    #[serde(rename = "coverUrl")]
    cover_url: Option<String>,
}

#[derive(Deserialize)]
struct SeriesDetailsResponse {
    series: SeriesDetails,
    volumes: Vec<Volume>,
}

#[derive(Deserialize)]
struct SeriesDetails {
    title: String,
    description: Option<String>,
    tags: Option<Vec<String>>,
    status: Option<i32>,
    banner: Option<Banner>,
}

impl SeriesDetails {
    fn to_s_manga(&self, creators: Option<&[Creator]>) -> SManga {
        SManga {
            title: Some(self.title.clone()),
            description: self.description.clone(),
            genre: self.tags.as_ref().map(|tags| tags.join(", ")),
            status: match self.status {
                Some(0) => 1,
                Some(1) => 2,
                Some(2) => 6,
                _ => 0,
            },
            author: creator_names(creators, 1),
            artist: creator_names(creators, 4),
            thumbnail_url: self
                .banner
                .as_ref()
                .and_then(|banner| banner.original_url.clone()),
            ..SManga::default()
        }
    }
}

fn creator_names(creators: Option<&[Creator]>, role: i32) -> Option<String> {
    let names: Vec<&str> = creators
        .unwrap_or_default()
        .iter()
        .filter(|creator| creator.role == Some(role))
        .filter_map(|creator| creator.name.as_deref())
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

#[derive(Deserialize)]
struct Banner {
    #[serde(rename = "originalUrl")]
    original_url: Option<String>,
}

#[derive(Deserialize)]
struct Volume {
    #[serde(default)]
    parts: Vec<Part>,
    volume: Option<VolumeInfo>,
}

#[derive(Deserialize)]
struct VolumeInfo {
    creators: Option<Vec<Creator>>,
    owned: Option<bool>,
}

#[derive(Deserialize)]
struct Creator {
    name: Option<String>,
    role: Option<i32>,
}

#[derive(Deserialize)]
struct Part {
    slug: String,
    title: String,
    launch: Option<Time>,
    number: Option<i32>,
    preview: Option<bool>,
    rental: Option<Rental>,
}

impl Part {
    fn is_locked(&self, owned: bool) -> bool {
        !owned && self.preview == Some(false) && self.rental.is_none()
    }

    fn to_s_chapter(&self, manga_title: &str, owned: bool) -> SChapter {
        let locked = self.is_locked(owned);
        let name = self
            .title
            .strip_prefix(manga_title)
            .unwrap_or(&self.title)
            .trim();
        let name = if name.is_empty() { &self.title } else { name };
        SChapter {
            url: self.slug.clone(),
            name: format!("{}{name}", if locked { "🔒 " } else { "" }),
            date_upload: self
                .launch
                .as_ref()
                .and_then(|launch| launch.seconds.as_deref())
                .and_then(|seconds| seconds.parse::<i64>().ok())
                .map_or(0, |seconds| seconds.saturating_mul(1000)),
            chapter_number: self.number.map_or(-1.0, chapter_number),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
struct Time {
    seconds: Option<String>,
}

#[derive(Deserialize)]
struct Rental {}

pub struct Jnovel {
    info: SourceInfo,
    net: Net,
    hide_locked: Mutex<bool>,
}

impl Jnovel {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = if lang == "en" {
            2_482_510_125_735_992_610
        } else {
            0
        };
        Self {
            info: SourceInfo {
                id,
                name: "J-Novel".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("J-Novel ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            hide_locked: Mutex::new(false),
        }
    }

    fn is_hide_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|value| *value)
    }

    async fn rsc(&self, url: String) -> Result<String, SourceError> {
        let response = self
            .net
            .send(
                Request::get(url)
                    .header("rsc", "1")
                    .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?
            .success()?;
        Ok(response.text())
    }

    fn series_url(page: i32) -> String {
        format!("{BASE_URL}/series?type=manga&page={page}")
    }

    async fn series_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let body = self.rsc(url).await?;
        let Some(data): Option<SeriesResponse> =
            extract(&body, &|value| value.get("seriesList").is_some())
        else {
            return Ok(empty_page());
        };
        Ok(MangasPage {
            mangas: data
                .series_list
                .series
                .iter()
                .map(SeriesItem::to_s_manga)
                .collect(),
            has_next_page: data.series_list.has_next_page(),
        })
    }

    async fn series_details(&self, manga: &SManga) -> Result<SeriesDetailsResponse, SourceError> {
        let body = self.rsc(format!("{BASE_URL}/series/{}", manga.url)).await?;
        extract(&body, &|value| {
            value.get("series").is_some() && value.get("volumes").is_some()
        })
        .ok_or_else(|| {
            SourceError::Other(
                "java.lang.IllegalArgumentException: Required value was null.".to_owned(),
            )
        })
    }

    fn preferences_list(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF.to_owned()),
            title: Some("Hide Locked Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.is_hide_locked()),
            default: false,
        }]
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "SChapter.chapter_number is f32 and Int.toFloat() does the same"
)]
fn chapter_number(number: i32) -> f32 {
    number as f32
}

fn empty_page() -> MangasPage {
    MangasPage {
        mangas: Vec::new(),
        has_next_page: false,
    }
}

fn thumbnail_url(raw: &str) -> Option<String> {
    let mut url = Url::parse(raw).ok()?;
    let segments: Vec<String> = url.path_segments()?.map(str::to_owned).collect();
    if segments.len() > 2 {
        let mut segments = segments;
        "1200".clone_into(segments.get_mut(2)?);
        url.path_segments_mut()
            .ok()?
            .clear()
            .extend(segments.iter().map(String::as_str));
    }
    Some(url.to_string())
}

fn selected_value(filters: &[FilterChange], position: i32, values: &[&str]) -> String {
    let state = filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    values.get(state).copied().unwrap_or("").to_owned()
}

fn iframe_selector() -> Result<Selector, SourceError> {
    Selector::parse("iframe[src^='https://labs.j-novel.club/embed/v2']")
        .map_err(|error| SourceError::Other(format!("invalid selector: {error}")))
}

#[async_trait]
impl Source for Jnovel {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort By".to_owned(),
                values: SORT_LABELS
                    .iter()
                    .map(|label| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Labels".to_owned(),
                values: LABEL_LABELS
                    .iter()
                    .map(|label| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Publication Status".to_owned(),
                values: STATUS_LABELS
                    .iter()
                    .map(|label| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Rentals".to_owned(),
                values: RENTAL_LABELS
                    .iter()
                    .map(|label| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(flag) = value
            && let Ok(mut hide) = self.hide_locked.lock()
        {
            *hide = flag;
        }
        Ok(self.preferences_list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.series_page(Self::series_url(page)).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/series"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("type", "manga");
            if !query.trim().is_empty() {
                pairs.append_pair("search", query);
            }
            let params = [
                ("sort", selected_value(filters, 0, SORT_VALUES)),
                ("label", selected_value(filters, 1, LABEL_VALUES)),
                ("status", selected_value(filters, 2, STATUS_VALUES)),
                ("rentals", selected_value(filters, 3, RENTAL_VALUES)),
            ];
            for (name, value) in params {
                if !value.is_empty() {
                    pairs.append_pair(name, &value);
                }
            }
        }
        self.series_page(url.to_string()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let data = self.series_details(&manga).await?;
        let hide_locked = self.is_hide_locked();
        let mut chapter_list = Vec::new();
        for volume in &data.volumes {
            let owned = volume.volume.as_ref().and_then(|info| info.owned) == Some(true);
            for part in &volume.parts {
                if hide_locked && part.is_locked(owned) {
                    continue;
                }
                chapter_list.push(part.to_s_chapter(&data.series.title, owned));
            }
        }
        chapter_list.reverse();
        let creators = data
            .volumes
            .first()
            .and_then(|volume| volume.volume.as_ref())
            .and_then(|info| info.creators.as_deref());
        let mut details = data.series.to_s_manga(creators);
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/series/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/read/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/read/{}", chapter.url)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let selector = iframe_selector()?;
        if doc.select(&selector).next().is_none() {
            return Err(SourceError::Other(
                "java.lang.Exception: Log in via WebView and purchase this chapter to read."
                    .to_owned(),
            ));
        }
        Err(SourceError::Unsupported)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_get_the_1200_variant() {
        assert_eq!(
            thumbnail_url("https://cdn.j-novel.club/pub/img/480/webp/01M/7/x.png").as_deref(),
            Some("https://cdn.j-novel.club/pub/img/1200/webp/01M/7/x.png")
        );
        assert_eq!(thumbnail_url("not a url"), None);
    }

    #[test]
    fn title_prefixes_are_removed_and_locked_parts_marked() {
        let part = Part {
            slug: "slug".to_owned(),
            title: "Series Name Volume 1 Chapter 7".to_owned(),
            launch: Some(Time {
                seconds: Some("1801242000".to_owned()),
            }),
            number: Some(7),
            preview: Some(false),
            rental: None,
        };
        let chapter = part.to_s_chapter("Series Name", false);
        assert_eq!(chapter.name, "🔒 Volume 1 Chapter 7");
        assert_eq!(chapter.chapter_number, 7.0);
        assert_eq!(chapter.date_upload, 1_801_242_000_000);
        let owned = part.to_s_chapter("Series Name", true);
        assert_eq!(owned.name, "Volume 1 Chapter 7");
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
