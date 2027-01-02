#[cfg(target_arch = "wasm32")]
mod wasm;

mod astro;
mod dto;
mod filters;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    ContentAccess, Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue,
    Preference, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use tokio::sync::Mutex as AsyncMutex;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::astro::islands;
use crate::dto::{
    Access, AccessToken, Aggregation, FilterRequest, FilterResponse, ItemList, Manifest,
    PriceResult, SearchRequest, SearchResponse, SeriesInfo, Volume, VolumeList,
};
use crate::filters::{
    BEST_SELLING, CATEGORIES, FREE, NEWEST, PUBLISHERS, TAG_GROUPS, TAGS, build_filters,
    build_search_request,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://tw.myrenta.com";
const DOMAIN: &str = "myrenta.com";
const COVER_URL: &str = "https://cover.myrenta.com";
const READER_URL: &str = "https://re-reader.myrenta.com";
const SOURCE_ID: i64 = 1_858_821_547_046_720_892;
const SHOW_LOCKED_PREF: &str = "show_locked";

pub struct Renta {
    info: SourceInfo,
    net: Net,
    clock: Clock,
    show_locked: AtomicBool,
    aggregations: Mutex<Option<Vec<Aggregation>>>,
    signed_cache: AsyncMutex<Option<(String, Vec<Url>)>>,
}

impl Renta {
    #[must_use]
    pub fn new(lang: &str, net: Net, clock: Clock) -> Self {
        let info = SourceInfo {
            id: SOURCE_ID,
            name: "Renta!".to_owned(),
            lang: lang.to_owned(),
            supports_latest: true,
            is_configurable: true,
            display_name: "Renta! (ZH-HANT)".to_owned(),
            base_url: Some(BASE_URL.to_owned()),
            home_url: Some(BASE_URL.to_owned()),
        };
        Self {
            info,
            net,
            clock,
            show_locked: AtomicBool::new(false),
            aggregations: Mutex::new(None),
            signed_cache: AsyncMutex::new(None),
        }
    }

    fn show_locked(&self) -> bool {
        self.show_locked.load(Ordering::Relaxed)
    }

    fn cached_aggregations(&self) -> Option<Vec<Aggregation>> {
        self.aggregations
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(SHOW_LOCKED_PREF.to_owned()),
            title: Some("顯示付費卷".to_owned()),
            summary: Some("未購買的卷只能試閱".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.show_locked()),
            default: false,
        }]
    }

    async fn post_search(&self, body: Vec<u8>) -> Result<Vec<u8>, SourceError> {
        let request = Request {
            method: "POST".to_owned(),
            url: format!("https://bff.{DOMAIN}/search"),
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: Some(body),
        };
        Ok(self.net.send(request).await?.success()?.body)
    }

    async fn preload_aggregations(&self) -> Result<(), SourceError> {
        let mut fields = vec![CATEGORIES, PUBLISHERS, TAGS];
        fields.extend(TAG_GROUPS.iter().map(|(field, _)| *field));
        let body = serde_json::to_vec(&FilterRequest::new(fields))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let raw = self.post_search(body).await?;
        let response: FilterResponse =
            serde_json::from_slice(&raw).map_err(|error| SourceError::Other(error.to_string()))?;
        if let Ok(mut guard) = self.aggregations.lock() {
            *guard = Some(response.aggregations);
        }
        Ok(())
    }

    async fn execute_search(&self, request: &SearchRequest) -> Result<MangasPage, SourceError> {
        let body =
            serde_json::to_vec(request).map_err(|error| SourceError::Other(error.to_string()))?;
        let raw = self.post_search(body).await?;
        let response: SearchResponse =
            serde_json::from_slice(&raw).map_err(|error| SourceError::Other(error.to_string()))?;
        let has_next_page = response.has_next_page();
        let mangas = response
            .records
            .into_iter()
            .map(|record| record.into_smanga(COVER_URL))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn browse(
        &self,
        page: i32,
        sort: (&'static str, &'static str),
    ) -> Result<MangasPage, SourceError> {
        let prices = if self.show_locked() {
            Vec::new()
        } else {
            vec![FREE.to_owned()]
        };
        let req = SearchRequest::browse(page - 1, sort, prices);
        self.execute_search(&req).await
    }

    async fn get_document(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let html = String::from_utf8(response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(Html::parse_document(&html))
    }

    async fn get_image_urls(&self, id: &str, access: Access) -> Result<Vec<String>, SourceError> {
        let referer = format!("{READER_URL}/viewer/{id}");
        let token = match access {
            Access::Free => {
                let url = format!("{READER_URL}/auth/free-token/{id}");
                Some(self.reader_token(url, &referer, None).await?)
            }
            Access::Owned => {
                let login_req = Request {
                    method: "GET".to_owned(),
                    url: format!("{BASE_URL}/api/gateway/token.php"),
                    headers: vec![("Referer".to_owned(), referer.clone())],
                    body: None,
                };
                let login_resp = self.net.send(login_req).await?.success()?;
                let parsed: AccessToken = serde_json::from_slice(&login_resp.body)
                    .map_err(|error| SourceError::Other(error.to_string()))?;
                let login = parsed
                    .access_token
                    .ok_or_else(|| SourceError::Other("請先在 WebView 登入".to_owned()))?;
                let url = format!("{READER_URL}/auth/token/{id}");
                Some(self.reader_token(url, &referer, Some(&login)).await?)
            }
            Access::Sample | Access::None => None,
        };
        let mut manifest_url =
            Url::parse(READER_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut segments = manifest_url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid reader url".to_owned()))?;
            segments.push("epub");
            if token.is_none() {
                segments.push("sample");
            }
            segments.push(id);
        }
        manifest_url
            .query_pairs_mut()
            .append_pair("caps", "avif,webp,jpeg");
        let mut headers = vec![("Referer".to_owned(), referer)];
        if let Some(tok) = &token {
            headers.push(("Authorization".to_owned(), format!("Bearer {tok}")));
        }
        let req = Request {
            method: "GET".to_owned(),
            url: manifest_url.to_string(),
            headers,
            body: None,
        };
        let resp = self.net.send(req).await?.success()?;
        let manifest: Manifest = serde_json::from_slice(&resp.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(manifest.pages.into_iter().map(|page| page.src).collect())
    }

    async fn reader_token(
        &self,
        url: String,
        referer: &str,
        bearer: Option<&str>,
    ) -> Result<String, SourceError> {
        let mut headers = vec![("Referer".to_owned(), referer.to_owned())];
        if let Some(token) = bearer {
            headers.push(("Authorization".to_owned(), format!("Bearer {token}")));
        }
        let req = Request {
            method: "GET".to_owned(),
            url,
            headers,
            body: None,
        };
        let resp = self.net.send(req).await?;
        if resp.code == 403 {
            return Err(SourceError::Other(
                "此卷已無法閱讀，請重新整理章節列表並清除章節快取".to_owned(),
            ));
        }
        let ok = resp.success()?;
        String::from_utf8(ok.body).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fresh_url(&self, volume: &str, expired: &Url) -> Result<Url, SourceError> {
        let mut guard = self.signed_cache.lock().await;
        let now_hour = (self.clock)() / 1000 / 3600;
        if let Some((cached_vol, urls)) = guard.as_ref()
            && cached_vol == volume
            && let Some(found) = urls.iter().find(|u| u.path() == expired.path())
            && url_hour(found).is_some_and(|h| h >= now_hour - 1)
        {
            return Ok(found.clone());
        }
        let (id, access_str) = volume
            .split_once('/')
            .ok_or_else(|| SourceError::Other("malformed volume fragment".to_owned()))?;
        let access = Access::parse(access_str)
            .ok_or_else(|| SourceError::Other("unknown chapter access".to_owned()))?;
        let raw_urls = self.get_image_urls(id, access).await?;
        let parsed: Vec<Url> = raw_urls
            .iter()
            .filter_map(|raw| Url::parse(raw).ok())
            .collect();
        let found = parsed
            .iter()
            .find(|u| u.path() == expired.path())
            .cloned()
            .ok_or_else(|| SourceError::Other("找不到此頁，請清除章節快取".to_owned()))?;
        *guard = Some((volume.to_owned(), parsed));
        drop(guard);
        Ok(found)
    }
}

fn url_hour(url: &Url) -> Option<i64> {
    url.query_pairs()
        .find(|(k, _)| k == "b")
        .and_then(|(_, v)| v.parse::<i64>().ok())
}

fn parse_volumes(document: &Html) -> Result<Vec<Volume>, SourceError> {
    let island = islands(document, "TitleList2")?
        .into_iter()
        .next()
        .ok_or_else(|| SourceError::Other("missing TitleList2 island".to_owned()))?;
    let list: VolumeList =
        serde_json::from_value(island).map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(list.volumes)
}

fn parse_manga(document: &Html, volumes: &[Volume]) -> Result<SManga, SourceError> {
    let first_vol = volumes
        .first()
        .ok_or_else(|| SourceError::Other("empty volume list".to_owned()))?;
    let cover_id = volumes
        .iter()
        .find(|v| !v.is_discontinued())
        .map_or(first_vol.id.as_str(), |v| v.id.as_str());
    let island = islands(document, "TitleAndInfo")?
        .into_iter()
        .next()
        .ok_or_else(|| SourceError::Other("missing TitleAndInfo island".to_owned()))?;
    let info: SeriesInfo =
        serde_json::from_value(island).map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(info.into_smanga(
        format!("{COVER_URL}/{cover_id}.jpg"),
        first_vol.detail.as_deref(),
    ))
}

fn parse_related(document: &Html) -> Result<Vec<SManga>, SourceError> {
    let mut related = Vec::new();
    for island in islands(document, "ItemList")? {
        let list: ItemList = serde_json::from_value(island)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        for item in list.items {
            if item.rank.is_none() {
                related.push(item.into_smanga(COVER_URL));
            }
        }
    }
    Ok(related)
}

fn resolve_target(url: &str) -> Option<(&'static str, String)> {
    let parsed = Url::parse(url).ok()?;
    let base = Url::parse(BASE_URL).ok()?;
    if parsed.host_str() != base.host_str() {
        return None;
    }
    let segments: Vec<&str> = parsed
        .path_segments()
        .map_or_default(|iter| iter.filter(|s| !s.is_empty()).collect());
    let kind = match segments.first().copied()? {
        "item" => "item",
        "title" | "read" | "smpl" => "title",
        _ => return None,
    };
    let id = segments
        .iter()
        .skip(1)
        .copied()
        .find(|&seg| seg != "comments")?;
    Some((kind, id.to_owned()))
}

#[async_trait]
impl Source for Renta {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let cached = self.cached_aggregations();
        if cached.is_none() {
            let _preloaded = self.preload_aggregations().await;
        }
        Ok(build_filters(cached.as_deref(), self.show_locked()))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(enabled) = value
        {
            self.show_locked.store(enabled, Ordering::Relaxed);
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, BEST_SELLING).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, NEWEST).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let cached = self.cached_aggregations();
        let req = build_search_request(page, query, filters, cached.as_deref(), self.show_locked());
        self.execute_search(&req).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let document = self
            .get_document(format!("{BASE_URL}/item/{}", manga.url))
            .await?;
        let price_sel = Selector::parse("#price-place")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let price_raw = document
            .select(&price_sel)
            .next()
            .and_then(|el| el.value().attr("data-price-result"))
            .ok_or_else(|| SourceError::Other("missing #price-place".to_owned()))?;
        let price_result: PriceResult = serde_json::from_str(price_raw)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let owned_ids = price_result.owned_ids();
        let volumes = parse_volumes(&document)?;
        let show_locked = self.show_locked();
        let chapters: Vec<SChapter> = volumes
            .iter()
            .filter(|vol| !vol.is_discontinued() || owned_ids.contains(&vol.id))
            .map(|vol| vol.to_schapter(COVER_URL, owned_ids.contains(&vol.id)))
            .filter(|ch| show_locked || ch.content_access != ContentAccess::Locked)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let updated_manga = parse_manga(&document, &volumes)?;
        let related = parse_related(&document).ok();
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters,
            related,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| format!("{BASE_URL}/item/{}", item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/title/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let access_str = chapter
            .memo
            .get("access")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SourceError::Other("missing access memo".to_owned()))?;
        let access = Access::parse(access_str)
            .ok_or_else(|| SourceError::Other("invalid access memo".to_owned()))?;
        if access == Access::None {
            return Ok(Vec::new());
        }
        let urls = self.get_image_urls(&chapter.url, access).await?;
        let pages = urls
            .into_iter()
            .enumerate()
            .filter_map(|(idx, url)| {
                let index = i32::try_from(idx).ok()?;
                Some(Page {
                    index,
                    url: String::new(),
                    image_url: Some(format!("{url}#{}/{}", chapter.url, access.as_str())),
                    music_key: None,
                })
            })
            .collect();
        Ok(pages)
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
        let raw = self.image_url(page).await?;
        let (request_url, fragment) = match raw.split_once('#') {
            Some((url, frag)) => (url, Some(frag)),
            None => (raw.as_str(), None),
        };
        let response = self.net.send(Request::get(request_url)).await?;
        let final_response = if response.code == 403
            && let Some(volume) = fragment
            && let Ok(parsed) = Url::parse(request_url)
            && url_hour(&parsed).is_some()
        {
            let fresh = self.fresh_url(volume, &parsed).await?;
            self.net
                .send(Request::get(fresh.to_string()))
                .await?
                .success()?
        } else {
            response.success()?
        };
        if let Some(tx) = progress {
            let _sent = tx.send(100).await;
        }
        Ok(final_response.into_fetched())
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(resolve_target(url).is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let Some((kind, id)) = resolve_target(url) else {
            return Err(SourceError::NotFound);
        };
        let document = self.get_document(format!("{BASE_URL}/{kind}/{id}")).await?;
        let volumes = parse_volumes(&document)?;
        let manga = parse_manga(&document, &volumes)?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }
}
