#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manga-meets.jp";
const API_URL: &str = "https://manga-meets.jp/api";
const SOURCE_ID: i64 = 2_561_264_003_659_474_410;
const PAGE_SIZE: &str = "20";
const FILTER_HINT: &str = "「リセット」をタップしてフィルターを読み込む";

const SORTS: &[(&str, &str); 5] = &[
    ("All", ""),
    ("新着順", "last_episode_published_at"),
    ("閲覧数順", "total_view_count"),
    ("スキ！数順", "loves_count"),
    ("担当希望数順", "editor_requests_count"),
];

const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

pub struct MangaMeets {
    info: SourceInfo,
    net: Net,
    filters: std::sync::Mutex<Option<Vec<(String, String)>>>,
}

impl MangaMeets {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaMeets".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MangaMeets ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            filters: std::sync::Mutex::new(None),
        }
    }

    fn cached_filters(&self) -> Option<Vec<(String, String)>> {
        self.filters.lock().ok().and_then(|guard| guard.clone())
    }

    async fn get<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid JSON: {error}")))
    }

    async fn load_filters(&self) -> Result<Vec<(String, String)>, SourceError> {
        let tags: GenreResponse = self.get(&format!("{API_URL}/official_tags.json")).await?;
        let genres: GenreResponse = self.get(&format!("{API_URL}/comic_genres.json")).await?;
        let mut entries: Vec<(String, String)> = tags
            .data
            .into_iter()
            .map(|genre| {
                let name = genre.attributes.name;
                (name.clone(), format!("tag:{name}"))
            })
            .collect();
        entries.extend(genres.data.into_iter().map(|genre| {
            let name = genre.attributes.name;
            (name.clone(), format!("genre:{name}"))
        }));
        if let Ok(mut guard) = self.filters.lock() {
            *guard = Some(entries.clone());
        }
        Ok(entries)
    }

    async fn list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let response: SeriesResponse = self.get(url).await?;
        let mangas = series_to_mangas(&response)?;
        Ok(MangasPage {
            mangas,
            has_next_page: response.data.attributes.current_page
                < response.data.attributes.total_page,
        })
    }

    fn build_filter_list(entries: Option<&[(String, String)]>) -> Vec<Filter> {
        let mut out = vec![Filter::Select {
            name: "Sort By".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        }];
        if let Some(entries) = entries.filter(|entries| !entries.is_empty()) {
            let mut values = vec!["All".to_owned()];
            values.extend(entries.iter().map(|(name, _)| name.clone()));
            out.push(Filter::Select {
                name: "Tags / Genres".to_owned(),
                values,
                default: 0,
            });
        }
        out
    }

    fn chapter_url(chapter: &SChapter) -> String {
        let uuid = chapter
            .memo
            .get("uuid")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let number = chapter
            .memo
            .get("chapter")
            .map_or_else(String::new, memo_number);
        format!("{BASE_URL}/comics/{uuid}/{number}")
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

fn memo_number(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other @ (Value::Null
        | Value::Bool(_)
        | Value::Number(_)
        | Value::Array(_)
        | Value::Object(_)) => other.to_string(),
    }
}

fn series_to_mangas(response: &SeriesResponse) -> Result<Vec<SManga>, SourceError> {
    let items: HashMap<&str, &IncludedItem> = response
        .included
        .iter()
        .map(|item| (item.id.as_str(), item))
        .collect();
    let mut mangas: Vec<SManga> = Vec::new();
    for reference in response.data.relationships.entries() {
        let Some(item) = items.get(reference.id.as_str()) else {
            return Err(SourceError::Other(format!(
                "missing included item {}",
                reference.id
            )));
        };
        let comic = item
            .relationships
            .as_ref()
            .and_then(|relationships| relationships.comic.as_ref())
            .and_then(|comic| comic.data.as_ref())
            .and_then(|comic| items.get(comic.id.as_str()))
            .copied()
            .unwrap_or(item);
        let thumbnail = item
            .relationships
            .as_ref()
            .and_then(|relationships| relationships.thumbnail_image.as_ref())
            .and_then(|thumbnail| thumbnail.data.as_ref())
            .and_then(|thumbnail| items.get(thumbnail.id.as_str()));
        let url = comic
            .attributes
            .dir_name
            .clone()
            .ok_or_else(|| SourceError::Other("missing comic dir name".to_owned()))?;
        let title = comic
            .attributes
            .title
            .clone()
            .ok_or_else(|| SourceError::Other("missing comic title".to_owned()))?;
        if mangas.iter().any(|manga| manga.url == url) {
            continue;
        }
        mangas.push(SManga {
            url,
            title: Some(title),
            thumbnail_url: thumbnail.and_then(|item| item.attributes.url.clone()),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn details(dto: &DetailsResponse) -> SManga {
    let images: HashMap<&str, Option<&str>> = dto
        .included
        .iter()
        .filter(|item| item.kind == "image")
        .map(|item| (item.id.as_str(), item.attributes.url.as_deref()))
        .collect();
    let genres: HashMap<&str, Option<&str>> = dto
        .included
        .iter()
        .filter(|item| item.kind == "comic_genre")
        .map(|item| (item.id.as_str(), item.attributes.name.as_deref()))
        .collect();
    let comic = &dto.data;
    let genre = comic
        .relationships
        .comic_genre
        .as_ref()
        .and_then(|wrapper| wrapper.data.as_ref())
        .and_then(|reference| genres.get(reference.id.as_str()).copied().flatten())
        .map(str::to_owned);
    let thumbnail_url = comic
        .relationships
        .thumbnail_image
        .as_ref()
        .and_then(|wrapper| wrapper.data.as_ref())
        .and_then(|reference| images.get(reference.id.as_str()).copied().flatten())
        .map(str::to_owned);
    SManga {
        title: Some(comic.attributes.title.clone()),
        author: comic
            .attributes
            .authors
            .as_ref()
            .map(|authors| authors.join(", ")),
        artist: comic
            .attributes
            .authors
            .as_ref()
            .map(|authors| authors.join(", ")),
        description: comic.attributes.outline.clone(),
        genre,
        status: if comic.attributes.finished == Some(true) {
            STATUS_COMPLETED
        } else {
            STATUS_ONGOING
        },
        thumbnail_url,
        initialized: true,
        ..SManga::default()
    }
}

fn to_chapter(attributes: &EpisodeAttributes, dir_name: &str) -> SChapter {
    let title = attributes.title.as_deref().unwrap_or_default();
    let suffix = if title.is_empty() {
        String::new()
    } else {
        format!(" - {title}")
    };
    let mut memo = Map::new();
    memo.insert("uuid".to_owned(), Value::from(dir_name));
    memo.insert("chapter".to_owned(), Value::from(attributes.sort_volume));
    SChapter {
        url: attributes.key.clone(),
        name: format!("Chapter {}{suffix}", attributes.volume),
        chapter_number: f32_from_i64(attributes.sort_volume),
        date_upload: attributes
            .published_at
            .as_deref()
            .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
            .map_or(0, |date| date.timestamp_millis()),
        memo,
        ..SChapter::default()
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "SChapter.chapter_number is f32 and chapter volumes are small"
)]
fn f32_from_i64(value: i64) -> f32 {
    value as f32
}

#[async_trait]
impl Source for MangaMeets {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(entries) = self.cached_filters() {
            return Ok(Self::build_filter_list(Some(&entries)));
        }
        let _preload = self.load_filters().await;
        let mut out = Self::build_filter_list(None);
        out.push(Filter::Separator {
            name: String::new(),
        });
        out.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        Ok(out)
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{API_URL}/comics/search.json?sort=weekly_view_count&page={page}&size={PAGE_SIZE}"
        );
        self.list(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{API_URL}/episodes/latest.json?page={page}&size={PAGE_SIZE}");
        self.list(&url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if Url::parse(query.trim()).is_ok_and(|url| matches!(url.scheme(), "http" | "https")) {
            return Err(SourceError::Other(
                "getMangaByUrl not implemented".to_owned(),
            ));
        }
        let mut url = Url::parse(&format!("{API_URL}/comics/search.json"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let sort = selected_sort(filters);
        let tag = self.selected_tag(filters);
        {
            let mut pairs = url.query_pairs_mut();
            if !query.trim().is_empty() {
                pairs.append_pair("keywords", query);
            }
            pairs.append_pair("size", PAGE_SIZE);
            pairs.append_pair("page", &page.to_string());
            if !sort.is_empty() {
                pairs.append_pair("sort", sort);
            }
            if let Some(tag) = tag {
                pairs.append_pair(&tag.0, &tag.1);
            }
        }
        self.list(url.as_str()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details_manga = if fetch_details {
            let response: DetailsResponse = self
                .get(&format!("{API_URL}/comics/{}.json", manga.url))
                .await?;
            details(&response)
        } else {
            manga.clone()
        };
        let chapter_list = if fetch_chapters {
            let response: ChapterResponse = self
                .get(&format!("{API_URL}/comics/{}/episodes.json", manga.url))
                .await?;
            let mut list: Vec<SChapter> = response
                .data
                .iter()
                .map(|entry| to_chapter(&entry.attributes, &manga.url))
                .collect();
            list.reverse();
            list
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details_manga,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/comics/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let Some(uuid) = chapter.memo.get("uuid").and_then(Value::as_str) else {
            return Err(SourceError::Other("missing chapter uuid".to_owned()));
        };
        let number = chapter
            .memo
            .get("chapter")
            .map(memo_number)
            .ok_or_else(|| SourceError::Other("missing chapter number".to_owned()))?;
        let response: ViewerResponse = self
            .get(&format!(
                "{API_URL}/comics/{uuid}/episodes/{number}/viewer.json"
            ))
            .await?;
        Ok(response
            .episode_pages
            .into_iter()
            .map(|page| Page {
                index: page.order_index,
                url: String::new(),
                image_url: Some(page.image.original_url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

impl MangaMeets {
    fn selected_tag(&self, filters: &[FilterChange]) -> Option<(String, String)> {
        let entries = self.cached_filters()?;
        let state = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)?;
        let index = usize::try_from(state).ok()?.checked_sub(1)?;
        let (_, value) = entries.get(index)?;
        let (parameter, name) = value.split_once(':')?;
        Some((parameter.to_owned(), name.to_owned()))
    }
}

fn selected_sort(filters: &[FilterChange]) -> &'static str {
    let state = filters
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state);
    let index = state
        .and_then(|state| usize::try_from(state).ok())
        .filter(|index| *index < SORTS.len())
        .unwrap_or_default();
    SORTS.get(index).unwrap_or(&SORTS[0]).1
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeriesResponse {
    data: SeriesData,
    #[serde(default)]
    included: Vec<IncludedItem>,
}

#[derive(Deserialize)]
struct SeriesData {
    attributes: SeriesAttributes,
    relationships: SeriesRelationships,
}

#[derive(Deserialize)]
struct SeriesRelationships {
    comics: Option<RelationListWrapper>,
    episodes: Option<RelationListWrapper>,
}

impl SeriesRelationships {
    fn entries(&self) -> &[RelationData] {
        if let Some(comics) = &self.comics {
            return &comics.data;
        }
        self.episodes
            .as_ref()
            .map_or(&[], |episodes| &episodes.data)
    }
}

#[derive(Deserialize)]
struct SeriesAttributes {
    total_page: i64,
    current_page: i64,
}

#[derive(Deserialize)]
struct IncludedItem {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    attributes: IncludedAttributes,
    relationships: Option<IncludedRelationships>,
}

#[derive(Deserialize)]
struct IncludedAttributes {
    dir_name: Option<String>,
    title: Option<String>,
    url: Option<String>,
    name: Option<String>,
}

#[derive(Deserialize)]
struct IncludedRelationships {
    comic: Option<RelationWrapper>,
    thumbnail_image: Option<RelationWrapper>,
}

#[derive(Deserialize)]
struct RelationListWrapper {
    data: Vec<RelationData>,
}

#[derive(Deserialize)]
struct RelationData {
    id: String,
}

#[derive(Deserialize)]
struct DetailsResponse {
    data: ComicData,
    #[serde(default)]
    included: Vec<IncludedItem>,
}

#[derive(Deserialize)]
struct ComicData {
    attributes: ComicDataAttributes,
    relationships: ComicDataRelationships,
}

#[derive(Deserialize)]
struct ComicDataAttributes {
    title: String,
    authors: Option<Vec<String>>,
    outline: Option<String>,
    finished: Option<bool>,
}

#[derive(Deserialize)]
struct ComicDataRelationships {
    comic_genre: Option<RelationWrapper>,
    thumbnail_image: Option<RelationWrapper>,
}

#[derive(Deserialize)]
struct RelationWrapper {
    data: Option<RelationData>,
}

#[derive(Deserialize)]
struct ChapterResponse {
    data: Vec<EpisodeEntry>,
}

#[derive(Deserialize)]
struct EpisodeEntry {
    attributes: EpisodeAttributes,
}

#[derive(Deserialize)]
struct EpisodeAttributes {
    key: String,
    title: Option<String>,
    volume: String,
    sort_volume: i64,
    published_at: Option<String>,
}

#[derive(Deserialize)]
struct ViewerResponse {
    episode_pages: Vec<EpisodePage>,
}

#[derive(Deserialize)]
struct EpisodePage {
    order_index: i32,
    image: EpisodeImage,
}

#[derive(Deserialize)]
struct EpisodeImage {
    original_url: String,
}

#[derive(Deserialize)]
struct GenreResponse {
    data: Vec<GenreData>,
}

#[derive(Deserialize)]
struct GenreData {
    attributes: GenreAttributes,
}

#[derive(Deserialize)]
struct GenreAttributes {
    name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_chapter_names_and_memos() {
        let attributes = EpisodeAttributes {
            key: "chapter-uuid".to_owned(),
            title: Some("隠し事".to_owned()),
            volume: "第一話".to_owned(),
            sort_volume: 1,
            published_at: Some("2026-12-01T14:04:41.000+09:00".to_owned()),
        };
        let chapter = to_chapter(&attributes, "dir-uuid");
        assert_eq!(chapter.name, "Chapter 第一話 - 隠し事");
        assert_eq!(chapter.url, "chapter-uuid");
        assert!((chapter.chapter_number - 1.0).abs() < f32::EPSILON);
        assert_eq!(chapter.memo.get("uuid"), Some(&Value::from("dir-uuid")));
        assert_eq!(chapter.date_upload, 1_796_101_481_000);
    }

    #[test]
    fn keeps_the_numeric_chapter_index() {
        let attributes = EpisodeAttributes {
            key: "k".to_owned(),
            title: None,
            volume: "2".to_owned(),
            sort_volume: 2,
            published_at: None,
        };
        let chapter = to_chapter(&attributes, "dir");
        assert_eq!(chapter.name, "Chapter 2");
        assert!((chapter.chapter_number - 2.0).abs() < f32::EPSILON);
        assert_eq!(chapter.date_upload, 0);
    }

    #[test]
    fn picks_the_sort_value() {
        let change = FilterChange {
            position: 0,
            select_state: Some(3),
            ..FilterChange::default()
        };
        assert_eq!(selected_sort(&[change]), "loves_count");
        assert_eq!(selected_sort(&[]), "");
    }

    #[test]
    fn builds_the_chapter_web_url_from_the_memo() {
        let mut memo = Map::new();
        memo.insert("uuid".to_owned(), Value::from("dir-uuid"));
        memo.insert("chapter".to_owned(), Value::from(1));
        let chapter = SChapter {
            memo,
            ..SChapter::default()
        };
        assert_eq!(
            MangaMeets::chapter_url(&chapter),
            "https://manga-meets.jp/comics/dir-uuid/1"
        );
    }
}
