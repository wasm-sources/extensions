use std::sync::Arc;

mod filters;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::Net;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, Request,
    SChapter, SManga, Source, SourceError, SourceInfo,
};
use tokio::sync::Mutex;
use tokio::sync::mpsc::Sender;
use url::Url;

const BASE_URL: &str = "https://mangamikan.com";
const SOURCE_ID: i64 = 6_285_849_454_370_177_738;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct MangaMikan {
    info: SourceInfo,
    net: Net,
    _clock: Clock,
    genres: Mutex<Option<Vec<(String, String)>>>,
}

impl MangaMikan {
    pub fn new(net: Net, clock: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaMikan (unoriginal)".to_owned(),
                lang: "en".to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: "MangaMikan (unoriginal) (EN)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _clock: clock,
            genres: Mutex::new(None),
        }
    }

    async fn search_with_default(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
        default_sort: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/browse"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            url.query_pairs_mut().append_pair("q", trimmed);
        }
        let genres = self.genres.lock().await.clone();
        filters::apply_filters(&mut url, filters, genres.as_deref(), default_sort);
        url.query_pairs_mut()
            .append_pair("per_page", "48")
            .append_pair("page", &page.to_string());
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let base = Url::parse(BASE_URL).map_err(|err| SourceError::Other(err.to_string()))?;
        parse::parse_listing(&response.text(), &base)
    }

    async fn by_url(&self, raw: &str) -> Result<MangasPage, SourceError> {
        let Ok(url) = Url::parse(raw) else {
            return Ok(MangasPage::default());
        };
        if url.host_str() != Some("mangamikan.com") {
            return Ok(MangasPage::default());
        }
        let segments: Vec<_> = url.path_segments().map_or_default(Iterator::collect);
        let Some(id) = segments.get(1).copied().filter(|s| !s.is_empty()) else {
            return Ok(MangasPage::default());
        };
        let slug = match segments.first().copied() {
            Some("title") => id.to_owned(),
            Some("read") => {
                let response = self.net.send(Request::get(url.as_str())).await?.success()?;
                parse::parse_reader_slug(&response.text())?
            }
            _ => return Ok(MangasPage::default()),
        };
        let update = self
            .manga_update(
                SManga {
                    url: slug,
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
        let url = format!("{BASE_URL}/title/{}", manga.url);
        let response = self.net.send(Request::get(&url)).await?.success()?;
        let base = Url::parse(&url).map_err(|err| SourceError::Other(err.to_string()))?;
        parse::parse_related(&response.text(), &base)
    }

    pub async fn fetch_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/browse")))
            .await?
            .success()?;
        let opts = parse::parse_genre_options(&response.text());
        *self.genres.lock().await = Some(opts.clone());
        Ok(opts)
    }
}

#[async_trait]
impl Source for MangaMikan {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_with_default(page, "", &[], filters::POPULAR_SORT)
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_with_default(page, "", &[], filters::DEFAULT_SORT)
            .await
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
        self.search_with_default(page, query, filters, filters::DEFAULT_SORT)
            .await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let genres = self.genres.lock().await.clone();
        Ok(filters::filter_list(genres.as_deref()))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}/title/{}", manga.url);
        let response = self.net.send(Request::get(&url)).await?.success()?;
        let base = Url::parse(&url).map_err(|err| SourceError::Other(err.to_string()))?;
        let html = response.text();
        let details = parse::parse_details(&html, &base, &manga.url)?;
        let chapters = parse::parse_chapters(&html)?;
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
        let manga_url = manga.map(|m| format!("{BASE_URL}/title/{}", m.url));
        let chapter_urls = chapters
            .iter()
            .map(|ch| Some(format!("{BASE_URL}/read/{}", ch.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE_URL}/read/{}", chapter.url);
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
