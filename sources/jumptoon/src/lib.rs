#[cfg(target_arch = "wasm32")]
mod wasm;

mod queries;
mod scramble;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;

use crate::queries::{
    COMICS_QUERY, CONTENT_QUERY, DETAILS_QUERY, GENRES, LATEST_QUERY, PREVIEW_QUERY, RANKING_QUERY,
    SEARCH_QUERY,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://jumptoon.com";
const SOURCE_ID: i64 = 2_618_336_401_735_517_644;
const PREF_HIDE_LOCKED: &str = "hide_locked";
const API_URL: &str = "https://api.g.jumptoon.com/query";

pub struct Jumptoon {
    info: SourceInfo,
    net: Net,
    now: Clock,
    hide_locked: Mutex<bool>,
}

#[derive(Deserialize)]
struct Envelope<T> {
    #[serde(default)]
    data: Option<T>,
    #[serde(default)]
    errors: Option<Vec<GraphQlError>>,
}

#[derive(Deserialize)]
struct GraphQlError {
    message: String,
}

#[derive(Deserialize)]
struct Series {
    id: String,
    name: String,
    #[serde(default, rename = "seriesThumbnailV2ImageUrl")]
    thumbnail: Option<String>,
    #[serde(default, rename = "pairedSeries")]
    paired: Option<Box<Self>>,
}

impl Series {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.clone(),
            title: Some(self.name.clone()),
            thumbnail_url: self.thumbnail.clone(),
            author: None,
            artist: None,
            description: None,
            genre: None,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct RankingResponse {
    #[serde(rename = "rankingFeedV2")]
    ranking_feed: RankingFeed,
}

#[derive(Deserialize)]
struct RankingFeed {
    #[serde(rename = "seriesList")]
    series_list: Vec<RankingSeries>,
}

#[derive(Deserialize)]
struct RankingSeries {
    series: Series,
}

#[derive(Deserialize)]
struct LatestResponse {
    #[serde(rename = "dailyUpdatedSeriesFeedList")]
    feeds: Vec<DailyUpdatedFeed>,
}

#[derive(Deserialize)]
struct DailyUpdatedFeed {
    #[serde(rename = "rankedSeriesList")]
    ranked: Vec<RankingSeries>,
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(rename = "searchSeries")]
    search_series: SearchSeries,
}

#[derive(Deserialize)]
struct SearchSeries {
    #[serde(rename = "totalCount")]
    total_count: i64,
    #[serde(rename = "seriesList")]
    series_list: Vec<Series>,
}

#[derive(Deserialize)]
struct DetailsResponse {
    series: SeriesDetails,
    #[serde(rename = "seriesEpisodeList")]
    episodes: Connection<Episode>,
    #[serde(rename = "seriesComicsList")]
    comics: Connection<Volume>,
}

#[derive(Deserialize)]
struct SeriesDetails {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    copyright: Option<String>,
    #[serde(default, rename = "seriesThumbnailV2ImageUrl")]
    thumbnail: Option<String>,
    #[serde(default, rename = "seriesStatusType")]
    status_type: Option<String>,
    #[serde(default, rename = "isSuspended")]
    is_suspended: bool,
    #[serde(default, rename = "genreTypes")]
    genre_types: Option<Vec<String>>,
    #[serde(default, rename = "authorList")]
    author_list: Option<Vec<SeriesAuthor>>,
}

#[derive(Deserialize)]
struct SeriesAuthor {
    author: Author,
}

#[derive(Deserialize)]
struct Author {
    name: String,
}

#[derive(Deserialize)]
struct Connection<T> {
    edges: Vec<Edge<T>>,
}

#[derive(Deserialize)]
struct Edge<T> {
    node: T,
}

#[derive(Deserialize)]
struct Episode {
    id: String,
    #[serde(rename = "seriesId")]
    series_id: String,
    #[serde(default)]
    number: Option<String>,
    notation: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default, rename = "publishStartDatetime")]
    publish_start: Option<String>,
    #[serde(default, rename = "offerType")]
    offer_type: Option<String>,
    #[serde(default, rename = "userSeriesEpisode")]
    session: Option<UserEpisode>,
}

#[derive(Deserialize)]
struct UserEpisode {
    #[serde(default, rename = "isPurchased")]
    is_purchased: bool,
    #[serde(default, rename = "rentalFinishedAt")]
    rental_finished_at: Option<String>,
}

#[derive(Deserialize)]
struct Volume {
    id: String,
    #[serde(rename = "seriesId")]
    series_id: String,
    #[serde(default)]
    number: Option<String>,
    notation: String,
    #[serde(default, rename = "publishStartDatetime")]
    publish_start: Option<String>,
    #[serde(default, rename = "previewPageCount")]
    preview_page_count: Option<String>,
    #[serde(default, rename = "userSeriesComics")]
    user_comics: Option<UserComics>,
}

#[derive(Deserialize)]
struct UserComics {
    #[serde(default, rename = "isPurchased")]
    is_purchased: bool,
}

#[derive(Deserialize)]
struct ContentResponse {
    content: Content,
}

#[derive(Deserialize)]
struct Content {
    #[serde(rename = "seriesId")]
    series_id: String,
    number: String,
    #[serde(rename = "scrambleAlgorithmType")]
    algorithm: String,
    #[serde(rename = "pageList")]
    page_list: Vec<ContentPage>,
}

#[derive(Deserialize)]
struct ContentPage {
    width: String,
    #[serde(rename = "imageUrl")]
    image_url: String,
}

impl Episode {
    fn is_locked(&self, now: i64) -> bool {
        self.offer_type.as_deref() != Some("FREE")
            && !self
                .session
                .as_ref()
                .is_some_and(|user| user.is_unlocked(now))
    }

    fn to_schapter(&self, now: i64) -> SChapter {
        let lock = if self.is_locked(now) { "🔒 " } else { "" };
        let name = match &self.title {
            Some(title) => format!("{lock}{} - {title}", self.notation),
            None => format!("{lock}{}", self.notation),
        };
        let mut memo = Map::new();
        memo.insert("seriesId".to_owned(), Value::from(self.series_id.clone()));
        SChapter {
            url: self.id.clone(),
            name,
            chapter_number: self
                .number
                .as_deref()
                .and_then(|number| number.parse::<f32>().ok())
                .unwrap_or(-1.0),
            scanlator: None,
            date_upload: self
                .publish_start
                .as_deref()
                .and_then(|date| date.parse::<i64>().ok())
                .unwrap_or(0),
            memo,
            ..Default::default()
        }
    }
}

impl UserEpisode {
    fn is_unlocked(&self, now: i64) -> bool {
        self.is_purchased
            || self
                .rental_finished_at
                .as_deref()
                .and_then(|date| date.parse::<i64>().ok())
                .is_some_and(|date| date > now)
    }
}

impl Volume {
    fn is_locked(&self) -> bool {
        self.user_comics
            .as_ref()
            .is_none_or(|user| !user.is_purchased)
    }

    fn to_schapter(&self) -> SChapter {
        let is_preview = self.is_locked()
            && self
                .preview_page_count
                .as_deref()
                .and_then(|count| count.parse::<i64>().ok())
                .is_some_and(|count| count > 0);
        let lock = if self.is_locked() { "🔒 " } else { "" };
        let preview = if is_preview { "(Preview) " } else { "" };
        let mut memo = Map::new();
        memo.insert("seriesId".to_owned(), Value::from(self.series_id.clone()));
        memo.insert(
            "type".to_owned(),
            Value::from(if is_preview { "preview" } else { "comics" }),
        );
        SChapter {
            url: self.id.clone(),
            name: format!("{lock}{preview}{}", self.notation),
            chapter_number: self
                .number
                .as_deref()
                .and_then(|number| number.parse::<f32>().ok())
                .unwrap_or(-1.0),
            scanlator: None,
            date_upload: self
                .publish_start
                .as_deref()
                .and_then(|date| date.parse::<i64>().ok())
                .unwrap_or(0),
            memo,
            ..Default::default()
        }
    }
}

fn genre_label(code: &str) -> String {
    GENRES
        .iter()
        .find(|(name, _)| *name == code)
        .map_or_else(|| code.to_owned(), |(_, label)| (*label).to_owned())
}

impl SeriesDetails {
    fn to_smanga(&self) -> SManga {
        let description = [self.description.clone(), self.copyright.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n\n");
        SManga {
            url: String::new(),
            title: Some(self.name.clone()),
            thumbnail_url: self.thumbnail.clone(),
            author: self.author_list.as_ref().map(|authors| {
                authors
                    .iter()
                    .map(|author| author.author.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
            artist: None,
            description: Some(description),
            genre: self.genre_types.as_ref().map(|genres| {
                genres
                    .iter()
                    .map(|code| genre_label(code))
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
            status: if self.is_suspended {
                6
            } else {
                match self.status_type.as_deref() {
                    Some("COMPLETED" | "ONE_SHOT") => 2,
                    _ => 1,
                }
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

impl Jumptoon {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Jump Toon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Jump Toon ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            hide_locked: Mutex::new(false),
        }
    }

    async fn post_query(
        &self,
        operation: &str,
        query: &str,
        variables: Option<String>,
    ) -> Result<Value, SourceError> {
        let body = graphql_body(operation, query, variables);
        let request = Request::post(API_URL, body.into_bytes())
            .header("Content-Type", "application/json")
            .header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn decode<T: DeserializeOwned>(value: Value) -> Result<T, SourceError> {
        let envelope: Envelope<Value> =
            serde_json::from_value(value).map_err(|error| SourceError::Other(error.to_string()))?;
        let errors = envelope.errors.map_or_else(String::new, |errors| {
            errors
                .into_iter()
                .map(|error| error.message)
                .collect::<Vec<_>>()
                .join("\n")
        });
        if !errors.is_empty() {
            return Err(SourceError::Other(errors));
        }
        let Some(data) = envelope.data else {
            return Err(SourceError::Other(
                "GraphQL response is missing the 'data' field".to_owned(),
            ));
        };
        serde_json::from_value(data).map_err(|error| SourceError::Other(error.to_string()))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/series/{}/", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        let path = if chapter.memo.contains_key("type") {
            "comics"
        } else {
            "episodes"
        };
        let series = chapter
            .memo
            .get("seriesId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        format!("{BASE_URL}/series/{series}/{path}/{}/", chapter.url)
    }

    async fn fetch_page_content(&self, chapter: &SChapter) -> Result<Content, SourceError> {
        let kind = chapter.memo.get("type").and_then(Value::as_str);
        let (query, operation) = match kind {
            Some("comics") => (COMICS_QUERY, "SeriesComicsViewerContent"),
            Some("preview") => (PREVIEW_QUERY, "SeriesComicsTrialPreviewContent"),
            _ => (CONTENT_QUERY, "SeriesEpisodePageData"),
        };
        let series = chapter
            .memo
            .get("seriesId")
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("Refresh chapter list".to_owned()))?;
        let variables = format!(
            "{{\"seriesId\":{},\"id\":{}}}",
            json_string(series),
            json_string(&chapter.url)
        );
        let value = self.post_query(operation, query, Some(variables)).await?;
        let response: ContentResponse = Self::decode(value)?;
        Ok(response.content)
    }
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned())
}

fn graphql_body(operation: &str, query: &str, variables: Option<String>) -> String {
    match variables {
        Some(variables) => format!(
            "{{\"operationName\":{},\"query\":{},\"variables\":{variables}}}",
            json_string(operation),
            json_string(query)
        ),
        None => format!(
            "{{\"operationName\":{},\"query\":{}}}",
            json_string(operation),
            json_string(query)
        ),
    }
}

#[async_trait]
impl Source for Jumptoon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let hide_locked = self.hide_locked.lock().is_ok_and(|value| *value);
        Ok(vec![Preference::SwitchPreference {
            key: Some(PREF_HIDE_LOCKED.to_owned()),
            title: Some("Hide Locked Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(hide_locked),
            default: false,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(value) = value
            && let Ok(mut hidden) = self.hide_locked.lock()
        {
            *hidden = value;
        }
        self.preferences().await
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let value = self
            .post_query("SeriesOverallRankingPage", RANKING_QUERY, None)
            .await?;
        let response: RankingResponse = Self::decode(value)?;
        Ok(MangasPage {
            mangas: response
                .ranking_feed
                .series_list
                .iter()
                .map(|item| item.series.to_smanga())
                .collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let value = self.post_query("TopPageData", LATEST_QUERY, None).await?;
        let response: LatestResponse = Self::decode(value)?;
        let mut seen = std::collections::HashSet::new();
        let mangas = response
            .feeds
            .into_iter()
            .flat_map(|feed| feed.ranked)
            .map(|item| item.series.to_smanga())
            .filter(|manga| seen.insert(manga.url.clone()))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let offset = (page - 1).saturating_mul(24);
        let variables = format!(
            "{{\"q\":{},\"offset\":{offset},\"first\":24}}",
            json_string(query)
        );
        let value = self
            .post_query("SearchSeries", SEARCH_QUERY, Some(variables))
            .await?;
        let response: SearchResponse = Self::decode(value)?;
        let series = response.search_series;
        let mangas = series
            .series_list
            .iter()
            .flat_map(|item| {
                let mut items = vec![item];
                if let Some(paired) = item.paired.as_deref() {
                    items.push(paired);
                }
                items
            })
            .map(Series::to_smanga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: i64::from(page) * 24 < series.total_count,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let variables = format!(
            "{{\"seriesId\":{},\"hasSession\":false}}",
            json_string(&manga.url)
        );
        let value = self
            .post_query("SeriesPageData", DETAILS_QUERY, Some(variables))
            .await?;
        let response: DetailsResponse = Self::decode(value)?;
        let hide_locked = self.hide_locked.lock().is_ok_and(|value| *value);
        let now = (self.now)();
        let mut chapters: Vec<SChapter> = response
            .episodes
            .edges
            .iter()
            .filter(|edge| !hide_locked || !edge.node.is_locked(now))
            .map(|edge| edge.node.to_schapter(now))
            .collect();
        chapters.extend(
            response
                .comics
                .edges
                .iter()
                .filter(|edge| !hide_locked || !edge.node.is_locked())
                .map(|edge| edge.node.to_schapter()),
        );
        let mut details = response.series.to_smanga();
        details.url.clone_from(&manga.url);
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let content = self.fetch_page_content(chapter).await?;
        let seed = scramble::seed_of(&content.series_id, &content.number);
        let algorithm = content.algorithm;
        Ok(content
            .page_list
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!(
                    "{}#{algorithm}:{seed}:{}",
                    page.image_url, page.width
                )),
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
        let fragment = url.split_once('#').map(|(_, fragment)| fragment.to_owned());
        let mut response = self.net.send(Request::get(url)).await?.success()?;
        if let Some(fragment) = fragment
            && let Some((algorithm, seed, width)) = scramble::parse_fragment(&fragment)
        {
            response.body = scramble::unscramble(&response.body, &algorithm, seed, width)?;
            response
                .headers
                .retain(|(name, _)| !name.eq_ignore_ascii_case("content-type"));
            response
                .headers
                .push(("content-type".to_owned(), "image/webp".to_owned()));
        }
        let fetched = response.into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphql_bodies_keep_the_kotlin_key_order() {
        assert_eq!(
            graphql_body("TopPageData", "query X", None),
            "{\"operationName\":\"TopPageData\",\"query\":\"query X\"}"
        );
        assert_eq!(
            graphql_body(
                "SearchSeries",
                "query X",
                Some("{\"q\":\"love\",\"offset\":24,\"first\":24}".to_owned())
            ),
            "{\"operationName\":\"SearchSeries\",\"query\":\"query X\",\"variables\":{\"q\":\"love\",\"offset\":24,\"first\":24}}"
        );
    }
}
