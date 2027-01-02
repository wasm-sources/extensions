use std::sync::Arc;

mod dto;
mod filters;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;

use async_trait::async_trait;
use ext_common::Net;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, Request,
    SChapter, SManga, Source, SourceError, SourceInfo,
};
use tokio::sync::Mutex;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::GenreOption;

const BASE_URL: &str = "https://underdogsscan.com";
const SOURCE_ID: i64 = 2_129_925_598_322_600_624;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct UnderDogsScans {
    info: SourceInfo,
    net: Net,
    clock: Clock,
    genres: Mutex<Option<Vec<GenreOption>>>,
}

impl UnderDogsScans {
    pub fn new(net: Net, clock: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "UnderDogs Scans".to_owned(),
                lang: "en".to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: "UnderDogs Scans (EN)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            clock,
            genres: Mutex::new(None),
        }
    }

    async fn fetch_list(&self, url: Url) -> Result<MangasPage, SourceError> {
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let base = Url::parse(BASE_URL).map_err(|err| SourceError::Other(err.to_string()))?;
        parse::parse_listing(&response.text(), &base)
    }

    async fn by_url(&self, raw: &str) -> Result<MangasPage, SourceError> {
        let Ok(url) = Url::parse(raw) else {
            return Ok(MangasPage::default());
        };
        if url.host_str() != Some("underdogsscan.com") {
            return Ok(MangasPage::default());
        }
        let segments: Vec<_> = url.path_segments().map_or_default(Iterator::collect);
        if !matches!(segments.first().copied(), Some("series" | "read")) {
            return Ok(MangasPage::default());
        }
        let Some(slug) = segments.get(1).copied().filter(|s| !s.is_empty()) else {
            return Ok(MangasPage::default());
        };
        let update = self
            .manga_update(
                SManga {
                    url: slug.to_owned(),
                    ..Default::default()
                },
                Vec::new(),
                true,
                false,
            )
            .await?;
        Ok(MangasPage {
            mangas: vec![update.manga],
            has_next_page: false,
        })
    }

    pub async fn related_mangas(&self, manga: &SManga) -> Result<Vec<SManga>, SourceError> {
        let url = format!("{BASE_URL}/series/{}", manga.url);
        let response = self.net.send(Request::get(&url)).await?.success()?;
        let base = Url::parse(&url).map_err(|err| SourceError::Other(err.to_string()))?;
        parse::parse_related(&response.text(), &base)
    }

    pub async fn fetch_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        let url = format!("{BASE_URL}/search");
        let response = self.net.send(Request::get(&url)).await?.success()?;
        let base = Url::parse(BASE_URL).map_err(|err| SourceError::Other(err.to_string()))?;
        let opts = parse::parse_genres(&response.text(), &base);
        let pairs = opts
            .iter()
            .map(|g| (g.name.clone(), g.slug.clone()))
            .collect();
        *self.genres.lock().await = Some(opts);
        Ok(pairs)
    }
}

#[async_trait]
impl Source for UnderDogsScans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/search"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("sort", "rating_desc");
        self.fetch_list(url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/search"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        url.query_pairs_mut().append_pair("page", &page.to_string());
        self.fetch_list(url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(raw) = query.strip_prefix("url:") {
            return self.by_url(raw).await;
        }
        let mut url = Url::parse(&format!("{BASE_URL}/search"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            if !query.trim().is_empty() {
                pairs.append_pair("q", query);
            }
        }
        let genres = self.genres.lock().await.clone();
        filters::apply_filters(&mut url, filters, genres.as_deref());
        self.fetch_list(url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let genres = self.genres.lock().await.clone();
        Ok(filters::filter_list(genres.as_deref()))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}/series/{}", manga.url);
        let response = self.net.send(Request::get(&url)).await?.success()?;
        let base = Url::parse(&url).map_err(|err| SourceError::Other(err.to_string()))?;
        let html = response.text();
        let known_dates: HashMap<String, i64> = chapters
            .into_iter()
            .map(|c| (c.url, c.date_upload))
            .collect();
        let details = parse::parse_details(&html, &base, &manga.url)?;
        let updated_chapters =
            parse::parse_chapters(&html, &base, &manga.url, &known_dates, (self.clock)())?;
        Ok(MangaUpdate {
            manga: details,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|m| format!("{BASE_URL}/series/{}", m.url));
        let chapter_urls = chapters
            .iter()
            .map(|ch| {
                let slug = ch
                    .memo
                    .get("slug")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                Some(format!("{BASE_URL}/read/{slug}/{}", ch.url))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let slug = chapter
            .memo
            .get("slug")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let url = format!("{BASE_URL}/read/{slug}/{}", chapter.url);
        let response = self.net.send(Request::get(&url)).await?.success()?;
        let base = Url::parse(&url).map_err(|err| SourceError::Other(err.to_string()))?;
        Ok(parse::parse_pages(&response.text(), &base))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        _progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page.image_url.as_deref().ok_or(SourceError::Unsupported)?;
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _index: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}
