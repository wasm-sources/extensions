mod html;
mod markdown;
mod parse;
mod search;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use futures_util::future::try_join_all;
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::doc_base_url;
use crate::parse::{ChapterData, ChapterListResponse, manga_path, manga_slug};
use crate::search::{Genres, Search};
use crate::sites::{Site, UrlLayout};

type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
const GENRE_CACHE_MS: i64 = 3 * 24 * 60 * 60 * 1000;

pub struct ZinMangaArt {
    site: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    genres: Mutex<Option<(i64, Genres)>>,
}

impl ZinMangaArt {
    #[must_use]
    pub fn new(site: Site, net: Net, now: Clock) -> Self {
        let info = SourceInfo {
            id: site.id,
            name: site.name.clone(),
            lang: site.lang.clone(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{} ({})", site.name, site.lang.to_uppercase()),
            base_url: Some(site.base_url.clone()),
            home_url: Some(site.base_url.clone()),
        };
        Self {
            site,
            info,
            net,
            now,
            genres: Mutex::new(None),
        }
    }

    fn search_base(&self) -> String {
        format!("{}{}", self.site.base_url, self.site.search_path)
    }

    fn manga_url(&self, manga: &SManga) -> String {
        if self.site.url_layout == UrlLayout::MangaSlugChapterSlug {
            format!("{}/manga/{}", self.site.base_url, manga.url)
        } else {
            format!("{}{}", self.site.base_url, manga.url)
        }
    }

    fn chapter_url(&self, chapter: &SChapter) -> Result<String, SourceError> {
        let base = &self.site.base_url;
        let slug = &chapter.url;
        match self.site.url_layout {
            UrlLayout::MangaSlugChapterSlug => {
                let manga = chapter
                    .memo
                    .get("mangaSlug")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| SourceError::Other("missing manga slug".to_owned()))?;
                Ok(format!("{base}/manga/{manga}/{slug}"))
            }
            UrlLayout::LegacyMangaPathChapterPath => Ok(format!("{base}{slug}")),
            UrlLayout::LegacyMangaPathChapterSlug => {
                let path = chapter
                    .memo
                    .get("mangaPath")
                    .and_then(serde_json::Value::as_str)
                    .filter(|_| !slug.contains('/'))
                    .ok_or_else(|| SourceError::Other("Refresh the chapter list.".to_owned()))?;
                Ok(format!("{base}{}/{slug}/", path.trim_end_matches('/')))
            }
        }
    }

    fn request(&self, url: impl Into<String>) -> Request {
        Request::get(url).header("Referer", format!("{}/", self.site.base_url))
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let request = self.request(url).header(
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        );
        let response = self.net.send(request).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn list(
        &self,
        page: i32,
        query: &str,
        search: &Search<'_>,
    ) -> Result<MangasPage, SourceError> {
        let url = search.url(http_url(&self.search_base())?, page, query)?;
        let (doc, base) = self.get_doc(url.into()).await?;
        parse::parse_manga_list(&doc, &base, self.site.url_layout)
    }

    async fn details(&self, manga: SManga) -> Result<SManga, SourceError> {
        let (doc, base) = self.get_doc(self.manga_url(&manga)).await?;
        let mut details = parse::parse_details(manga, &doc, &base, self.site.url_layout)?;
        details.initialized = true;
        Ok(details)
    }

    async fn manga_by_url(&self, url: &Url) -> Result<MangasPage, SourceError> {
        if url.host_str() != http_url(&self.site.base_url)?.host_str()
            || url.path_segments().and_then(|mut path| path.next()) != Some("manga")
        {
            return Ok(MangasPage::default());
        }
        let Some(slug) = manga_slug(url) else {
            return Ok(MangasPage::default());
        };
        let manga = self
            .details(SManga {
                url: manga_path(&slug, self.site.url_layout),
                ..SManga::default()
            })
            .await?;
        Ok(MangasPage {
            mangas: vec![manga],
            has_next_page: false,
        })
    }

    async fn chapter_data(&self, url: &Url, page: i32) -> Result<ChapterData, SourceError> {
        let mut url = url.clone();
        url.query_pairs_mut().append_pair("page", &page.to_string());
        let response = self
            .net
            .send(self.request(url.to_string()).header("Accept", "*/*"))
            .await?
            .success()?;
        serde_json::from_slice::<ChapterListResponse>(&response.body)
            .map(|response| response.data)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let layout = self.site.url_layout;
        let slug = match layout {
            UrlLayout::MangaSlugChapterSlug => manga.url.as_str(),
            UrlLayout::LegacyMangaPathChapterPath | UrlLayout::LegacyMangaPathChapterSlug => manga
                .url
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or_default(),
        };
        let mut url = http_url(&format!(
            "{}/api/comics/{slug}/chapters",
            self.site.base_url
        ))?;
        url.set_query(Some("per_page=100&order=desc"));
        let first = self.chapter_data(&url, 1).await?;
        let remaining =
            try_join_all((2..=first.last_page).map(|page| self.chapter_data(&url, page))).await?;
        Ok(first
            .chapters
            .into_iter()
            .chain(remaining.into_iter().flat_map(|page| page.chapters))
            .map(|chapter| chapter.into_chapter(slug, layout))
            .collect())
    }

    async fn fetch_genres(&self) -> Result<Genres, SourceError> {
        let (doc, base) = self.get_doc(self.search_base()).await?;
        parse::parse_genres(&doc, &base)
    }

    fn cached_genres(&self) -> Option<(i64, Genres)> {
        self.genres.lock().ok().and_then(|cache| cache.clone())
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(self.request(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn http_url(url: &str) -> Result<Url, SourceError> {
    Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))
}

#[async_trait]
impl Source for ZinMangaArt {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let cached = self.cached_genres();
        if cached
            .as_ref()
            .is_none_or(|(timestamp, _)| (self.now)().saturating_sub(*timestamp) > GENRE_CACHE_MS)
            && let Ok(genres) = self.fetch_genres().await
            && let Ok(mut cache) = self.genres.lock()
        {
            *cache = Some(((self.now)(), genres));
        }
        Ok(search::filters(cached.as_ref().map(|(_, genres)| genres)))
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "", &Search::sorted(search::POPULAR)).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "", &Search::sorted(search::LATEST)).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = http_url(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return self.manga_by_url(&url).await;
        }
        let cached = self.cached_genres();
        let search = Search::from_changes(filters, cached.as_ref().map(|(_, genres)| genres))?;
        self.list(page, query, &search).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (manga, chapters) = match (fetch_details, fetch_chapters) {
            (true, true) => futures_util::try_join!(self.details(manga.clone()), self.chapters(&manga))?,
            (true, false) => (self.details(manga).await?, chapters),
            (false, true) => {
                let chapters = self.chapters(&manga).await?;
                (manga, chapters)
            }
            (false, false) => return Err(SourceError::Other("getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)".to_owned())),
        };
        Ok(MangaUpdate {
            manga,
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
            manga.map(|manga| self.manga_url(manga)),
            chapters
                .iter()
                .map(|chapter| self.chapter_url(chapter).ok())
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(self.chapter_url(chapter)?).await?;
        parse::parse_pages(&doc, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch_to_file(&self.image_url(page).await?).await?;
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}
