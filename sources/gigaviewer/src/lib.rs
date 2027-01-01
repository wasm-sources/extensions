mod dto;
mod html;
mod queries;
mod unscramble;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::cmp::Reverse;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::{DateTime, Datelike, Weekday};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    OrderedMap, ReadableProduct, SearchResponse, SeriesDetails, SeriesListItem, SeriesListNode,
    SeriesResponse, ViewerDto,
};
use crate::html::{
    doc_base_url, parse_comic_border_popular, parse_episode_json, parse_series_id,
    parse_shonen_jump_plus_series, parse_yoru_sunday,
};
use crate::queries::{
    OrderedVars, SEARCH_QUERY, SERIES_QUERY, SearchVariables, SeriesVariables, graphql_body,
    graphql_errors, parse_graphql, series_list_query,
};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const HIDE_LOCKED_PREF_KEY: &str = "hide_locked";
const HIDE_UNAVAILABLE_PREF_KEY: &str = "hide_unavailable";
const COLLECTION_FILTER_NAME: &str = "コレクション";
const TOKYO_OFFSET_MS: i64 = 9 * 3600 * 1000;

#[derive(Default)]
struct Prefs {
    hide_locked: bool,
    hide_unavailable: bool,
}

pub struct GigaViewer {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    prefs: Mutex<Prefs>,
}

impl GigaViewer {
    #[must_use]
    pub fn new(config: Site, net: Net, now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: config.supports_latest,
            is_configurable: true,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            net,
            now,
            prefs: Mutex::new(Prefs::default()),
        }
    }

    fn api_url(&self) -> String {
        format!("{}/graphql", self.config.base_url)
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn prefs_snapshot(&self) -> (bool, bool) {
        self.prefs.lock().map_or((false, false), |guard| {
            (guard.hide_locked, guard.hide_unavailable)
        })
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let (hide_locked, hide_unavailable) = self.prefs_snapshot();
        vec![
            Preference::SwitchPreference {
                key: Some(HIDE_LOCKED_PREF_KEY.to_owned()),
                title: Some("Hide Paid Chapters".to_owned()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: Some(hide_locked),
                default: false,
            },
            Preference::SwitchPreference {
                key: Some(HIDE_UNAVAILABLE_PREF_KEY.to_owned()),
                title: Some("Hide Unavailable Chapters".to_owned()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: Some(hide_unavailable),
                default: false,
            },
        ]
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn post_graphql<V: Serialize, T: DeserializeOwned>(
        &self,
        query: &str,
        variables: V,
    ) -> Result<T, SourceError> {
        let body = graphql_body(query, variables)?;
        let req = Request::post(self.api_url(), body).header("Content-Type", "application/json");
        let response = self.net.send(req).await?;
        let text = response.text();
        if !(200..300).contains(&response.code) {
            if let Some(message) = graphql_errors(&text) {
                return Err(SourceError::Other(message));
            }
            response.success()?;
        }
        parse_graphql(&text)
    }

    async fn fetch_series_list(&self, ids: &[String]) -> Result<Vec<SeriesListItem>, SourceError> {
        let variables: Vec<(String, String)> = ids
            .iter()
            .enumerate()
            .map(|(index, id)| {
                let node_id = if id.contains(':') {
                    id.clone()
                } else {
                    format!("SerialGroup:{id}")
                };
                (format!("id{index}"), STANDARD.encode(node_id.as_bytes()))
            })
            .collect();
        let keys: Vec<String> = variables.iter().map(|(key, _)| key.clone()).collect();
        let query = series_list_query(&keys);
        let nodes: OrderedMap<SeriesListNode> =
            self.post_graphql(&query, OrderedVars(&variables)).await?;
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        for (_, node) in nodes.0 {
            for edge in node.series.edges {
                if seen.insert(edge.node.database_id.clone()) {
                    items.push(edge.node);
                }
            }
        }
        Ok(items)
    }

    async fn fetch_collection(&self, ids: &[String]) -> Result<Vec<SManga>, SourceError> {
        if self.config.has_quirk(Quirk::ShonenJumpPlusSeriesPages) {
            let path = ids.first().map_or_default(String::as_str);
            return self
                .fetch_shonen_jump_plus_page(path, "ul.series-list li a")
                .await;
        }
        if self.config.has_quirk(Quirk::YoruSundayCollection) && ids.is_empty() {
            let (doc, base) = self
                .get_doc(format!("{}/series/yoru-sunday", self.config.base_url))
                .await?;
            return parse_yoru_sunday(&doc, &base);
        }
        let items = self.fetch_series_list(ids).await?;
        series_items_to_mangas(&items)
    }

    async fn fetch_shonen_jump_plus_page(
        &self,
        path: &str,
        selector: &str,
    ) -> Result<Vec<SManga>, SourceError> {
        let (doc, base) = self
            .get_doc(format!("{}/series{path}", self.config.base_url))
            .await?;
        parse_shonen_jump_plus_series(&doc, &base, selector)
    }

    async fn fetch_series_id(&self, url: &str) -> Result<String, SourceError> {
        let (doc, _) = self.get_doc(url.to_owned()).await?;
        parse_series_id(&doc)
    }

    async fn fetch_series(&self, id: &str) -> Result<SeriesDetails, SourceError> {
        let response: SeriesResponse = self
            .post_graphql(SERIES_QUERY, SeriesVariables { id })
            .await?;
        Ok(response.series)
    }

    async fn fetch_readable_products(
        &self,
        series_id: &str,
        kind: &str,
        count: usize,
    ) -> Result<Vec<ReadableProduct>, SourceError> {
        let mut products = Vec::new();
        while products.len() < count {
            let mut url = self.base()?;
            url.set_path("/api/viewer/pagination_readable_products");
            url.query_pairs_mut()
                .append_pair("type", kind)
                .append_pair("aggregate_id", series_id)
                .append_pair("sort_order", "desc")
                .append_pair("offset", &products.len().to_string());
            let response = self
                .net
                .send(Request::get(url.to_string()))
                .await?
                .success()?;
            let batch: Vec<ReadableProduct> = serde_json::from_str(&response.text())
                .map_err(|error| SourceError::Other(format!("parse readable products: {error}")))?;
            if batch.is_empty() {
                break;
            }
            products.extend(batch);
        }
        Ok(products)
    }

    fn is_magazine_list(&self, ids: &[String]) -> bool {
        !self.config.magazines.is_empty()
            && !ids.is_empty()
            && ids
                .iter()
                .all(|id| self.config.magazines.iter().any(|m| m.url() == *id))
    }

    async fn fetch_magazine_listings(&self) -> Result<Vec<SManga>, SourceError> {
        let mut mangas = Vec::new();
        for magazine in &self.config.magazines {
            let newest = self
                .fetch_readable_products(&magazine.database_id, "magazine", 1)
                .await?
                .into_iter()
                .next();
            if let Some(issue) = newest {
                let mut memo = serde_json::Map::new();
                memo.insert(
                    "path".to_owned(),
                    serde_json::Value::String(format!("/magazine/{}", issue.id)),
                );
                mangas.push(SManga {
                    url: magazine.url(),
                    title: Some(magazine.title.clone()),
                    thumbnail_url: issue.thumbnail_uri,
                    memo,
                    ..SManga::default()
                });
            }
        }
        Ok(mangas)
    }

    fn is_unavailable(&self, product: &ReadableProduct) -> bool {
        product.purchase_info.unavailable
            || (self.config.has_quirk(Quirk::NullStatusUnavailable) && product.status.is_none())
    }

    fn manga_url(&self, manga: &SManga) -> Result<String, SourceError> {
        let path = manga
            .memo
            .get("path")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SourceError::Other("missing manga memo.path".to_owned()))?;
        Ok(format!("{}{path}", self.config.base_url))
    }

    fn chapter_url(&self, chapter: &SChapter) -> Result<String, SourceError> {
        let kind = chapter
            .memo
            .get("type")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SourceError::Other("missing chapter memo.type".to_owned()))?;
        Ok(format!("{}/{kind}/{}", self.config.base_url, chapter.url))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let first_segment = url.path_segments().and_then(|mut segs| segs.next());
        if !matches!(first_segment, Some("episode" | "volume")) {
            return Ok(None);
        }
        let series_id = self.fetch_series_id(url.as_str()).await?;
        let series = self.fetch_series(&series_id).await?;
        Ok(Some(series.to_s_manga()?))
    }

    fn tokyo_weekday(&self) -> &'static str {
        let tokyo_ms = (self.now)().saturating_add(TOKYO_OFFSET_MS);
        let dt = DateTime::from_timestamp_millis(tokyo_ms).unwrap_or_default();
        match dt.weekday() {
            Weekday::Mon => "monday",
            Weekday::Tue => "tuesday",
            Weekday::Wed => "wednesday",
            Weekday::Thu => "thursday",
            Weekday::Fri => "friday",
            Weekday::Sat => "saturday",
            Weekday::Sun => "sunday",
        }
    }
}

fn series_items_to_mangas(items: &[SeriesListItem]) -> Result<Vec<SManga>, SourceError> {
    let mut mangas = Vec::with_capacity(items.len());
    for item in items {
        if let Some(manga) = item.to_s_manga()? {
            mangas.push(manga);
        }
    }
    Ok(mangas)
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for GigaViewer {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        if self.config.has_quirk(Quirk::ComicBorderPopular) {
            let (doc, base) = self.get_doc(self.config.base_url.clone()).await?;
            return Ok(MangasPage {
                mangas: parse_comic_border_popular(&doc, &base)?,
                has_next_page: false,
            });
        }
        if self.config.has_quirk(Quirk::ShonenJumpPlusSeriesPages) {
            let mangas = self
                .fetch_shonen_jump_plus_page("", "ul.series-list li a")
                .await?;
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let mut items = self.fetch_series_list(&self.config.series_list_ids).await?;
        items.sort_by_key(|item| Reverse(item.like_count));
        Ok(MangasPage {
            mangas: series_items_to_mangas(&items)?,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        if self.config.has_quirk(Quirk::ShonenJumpPlusSeriesPages) {
            let day = self.tokyo_weekday();
            let selector = format!("h2.series-list-date-week.{day} + ul.series-list li a");
            let mangas = self.fetch_shonen_jump_plus_page("", &selector).await?;
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let mut items = self.fetch_series_list(&self.config.series_list_ids).await?;
        items.sort_by_key(|item| Reverse(item.latest_published_at()));
        Ok(MangasPage {
            mangas: series_items_to_mangas(&items)?,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        if !query.trim().is_empty() {
            let response: SearchResponse = self
                .post_graphql(SEARCH_QUERY, SearchVariables { keyword: query })
                .await?;
            let mut items: Vec<SeriesListItem> = response
                .search_series
                .edges
                .into_iter()
                .map(|edge| edge.node)
                .collect();
            items.sort_by_key(SeriesListItem::is_volume_only);
            return Ok(MangasPage {
                mangas: series_items_to_mangas(&items)?,
                has_next_page: false,
            });
        }
        let state = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0);
        let option =
            self.config.filter_options.get(state).ok_or_else(|| {
                SourceError::Other("no collection filter option selected".to_owned())
            })?;
        let mangas = if self.is_magazine_list(&option.ids) {
            self.fetch_magazine_listings().await?
        } else {
            self.fetch_collection(&option.ids).await?
        };
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if self.config.filter_options.is_empty() {
            return Ok(Vec::new());
        }
        Ok(vec![Filter::Select {
            name: COLLECTION_FILTER_NAME.to_owned(),
            values: self
                .config
                .filter_options
                .iter()
                .map(|option| option.label.clone())
                .collect(),
            default: 0,
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let PrefValue::Bool(enabled) = value
            && let Ok(mut guard) = self.prefs.lock()
        {
            match position {
                0 => guard.hide_locked = enabled,
                1 => guard.hide_unavailable = enabled,
                _ => {}
            }
        }
        Ok(self.build_preferences())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series_id = if manga.url.starts_with('/') {
            let full_url = format!("{}{}", self.config.base_url, manga.url);
            self.fetch_series_id(&full_url).await?
        } else {
            manga.url.clone()
        };
        let series = self.fetch_series(&series_id).await?;
        let details = series.to_s_manga()?;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        let (hide_locked, hide_unavailable) = self.prefs_snapshot();
        let episodes = self
            .fetch_readable_products(&series_id, "episode", series.episodes.total_count)
            .await?;
        let volumes = self
            .fetch_readable_products(&series_id, "volume", series.volumes.total_count)
            .await?;
        let mut chapter_list = Vec::with_capacity(episodes.len() + volumes.len());
        for product in episodes.into_iter().chain(volumes) {
            let unavailable = self.is_unavailable(&product);
            if (hide_locked && product.is_locked()) || (hide_unavailable && unavailable) {
                continue;
            }
            chapter_list.push(product.to_s_chapter(unavailable)?);
        }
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
        let manga_url = manga.map(|item| self.manga_url(item)).transpose()?;
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            chapter_urls.push(Some(self.chapter_url(chapter)?));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _) = self.get_doc(self.chapter_url(chapter)?).await?;
        let raw_json = parse_episode_json(&doc)?;
        let viewer: ViewerDto = serde_json::from_str(&raw_json)
            .map_err(|error| SourceError::Other(format!("parse viewer json: {error}")))?;
        let Some(page_structure) = viewer.readable_product.page_structure else {
            return Err(SourceError::Other(
                "This chapter is either unavailable or must be purchased.".to_owned(),
            ));
        };
        if page_structure.pages.is_empty() {
            return Err(SourceError::Other(
                "This chapter is either unavailable or must be purchased.".to_owned(),
            ));
        }
        let is_scrambled = page_structure.cho_ju_giga == "baku";
        let mut pages = Vec::new();
        for page in page_structure
            .pages
            .into_iter()
            .filter(|page| page.kind.as_deref() == Some("main"))
        {
            let src = page
                .src
                .ok_or_else(|| SourceError::Other("missing page src".to_owned()))?;
            let index = i32::try_from(pages.len()).unwrap_or(i32::MAX);
            pages.push(Page {
                index,
                url: String::new(),
                image_url: Some(if is_scrambled {
                    format!("{src}#scramble")
                } else {
                    src
                }),
                music_key: None,
            });
        }
        Ok(pages)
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
        let is_scrambled =
            Url::parse(&url).is_ok_and(|parsed| parsed.fragment() == Some("scramble"));
        let mut response = self.net.send(Request::get(url)).await?.success()?;
        if is_scrambled {
            response.body = unscramble::unscramble_jpeg(&response.body)?;
            response
                .headers
                .retain(|(name, _)| !name.eq_ignore_ascii_case("content-type"));
            response
                .headers
                .push(("content-type".to_owned(), "image/jpeg".to_owned()));
        }
        let fetched = response.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
    fn tokyo_weekday_uses_jst_offset() {
        let net = Net::Tape("unused".into());
        let source = GigaViewer::new(
            sites::site("shonenjumpplus").unwrap(),
            net,
            Arc::new(|| 1_735_657_200_000),
        );
        assert_eq!(source.tokyo_weekday(), "wednesday");
    }

    #[tokio::test]
    async fn preferences_toggle_paid_and_unavailable_flags() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let source = GigaViewer::new(sites::site("comicgardo").unwrap(), net, Arc::new(|| 0));
        let prefs = source.set_preference(0, PrefValue::Bool(true)).await?;
        assert!(matches!(
            prefs.first(),
            Some(Preference::SwitchPreference {
                current_value: Some(true),
                ..
            })
        ));
        let prefs = source.set_preference(1, PrefValue::Bool(true)).await?;
        assert!(matches!(
            prefs.get(1),
            Some(Preference::SwitchPreference {
                current_value: Some(true),
                ..
            })
        ));
        Ok(())
    }
}
