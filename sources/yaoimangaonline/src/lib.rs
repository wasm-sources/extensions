mod filters;
mod markdown;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::{Mutex, mpsc::Sender};
use url::Url;

use crate::filters::FilterCache;
use crate::parse::{Document, ListKind, other};

const HOST: &str = "yaoimangaonline.com";
const BASE: &str = "https://yaoimangaonline.com";
const ROOT: &str = "https://yaoimangaonline.com/";
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct YaoiMangaOnline {
    info: SourceInfo,
    language_tag: Option<&'static str>,
    net: Net,
    now: Clock,
    filters: Mutex<FilterCache>,
}

impl YaoiMangaOnline {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let (id, language_tag) = match lang {
            "en" => (9_170_758_785_588_278_310, Some("english-yaoi")),
            "es" => (6_023_955_409_820_928_295, Some("spanish")),
            "ja" => (538_554_294_784_343_580, Some("japanese-yaoi")),
            "ko" => (5_411_991_591_973_083_095, Some("korean")),
            "zh" => (5_333_366_346_732_866_061, Some("chinese-yaoi")),
            _ => (7_988_826_691_692_266_469, None),
        };
        Self {
            info: SourceInfo {
                id,
                name: "Yaoi Manga Online".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Yaoi Manga Online ({})", lang.to_uppercase()),
                base_url: Some(BASE.to_owned()),
                home_url: Some(BASE.to_owned()),
            },
            language_tag,
            net,
            now,
            filters: Mutex::new(FilterCache::default()),
        }
    }

    async fn document(&self, url: &str, ensure_success: bool) -> Result<Document, SourceError> {
        let url = Url::parse(url).map_err(other)?;
        let request = Request::get(url.as_str())
            .header("Referer", ROOT)
            .header("Cache-Control", "max-age=600")
            .header(
                "Accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            );
        let response = self.net.send(request).await?;
        let response = if ensure_success {
            response.success()?
        } else {
            response
        };
        Document::new(Html::parse_document(&response.text()), &response.url)
    }

    async fn listing(&self, url: &str) -> Result<MangasPage, SourceError> {
        let doc = self.document(url, true).await?;
        Ok(MangasPage {
            mangas: doc.list(ListKind::Listing)?,
            has_next_page: doc.first(".herald-pagination > .next")?.is_some(),
        })
    }

    async fn search_url(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let mut mangas = Vec::new();
        if let Some(slug) = parse::manga_slug(url) {
            let mut url = Url::parse(ROOT).map_err(other)?;
            url.path_segments_mut()
                .map_err(|()| other("invalid base URL"))?
                .clear()
                .push(&slug)
                .push("");
            let doc = self.document(url.as_str(), false).await?;
            if doc.first("article.herald-single")?.is_some() {
                let mut manga = doc.details()?;
                manga.url = format!("/{slug}/");
                manga.initialized = true;
                mangas.push(manga);
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    pub async fn related_mangas(&self, manga: &SManga) -> Result<Vec<SManga>, SourceError> {
        self.document(&site_url(&manga.url), true)
            .await?
            .list(ListKind::Related)
    }

    async fn image(&self, url: &str) -> Result<Fetched, SourceError> {
        let request = Request::get(url).header("Referer", ROOT).header(
            "Accept",
            "image/avif,image/webp,image/apng,image/*,*/*;q=0.8",
        );
        Ok(self.net.send(request).await?.success()?.into_fetched())
    }
}

#[async_trait]
impl Source for YaoiMangaOnline {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.filter_list().await)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(&filters::popular_url(self.language_tag, page))
            .await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return self.search_url(&url).await;
        }
        self.listing(&self.filtered_url(page, query, changes).await)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(other(
                "java.lang.IllegalStateException: getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)",
            ));
        }
        let doc = self.document(&site_url(&manga.url), true).await?;
        let mut manga = doc.details()?;
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters: doc.chapters()?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| site_url(&manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(site_url(&chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.document(&site_url(&chapter.url), true).await?.pages()
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| other("java.lang.Exception: getImageUrl not implemented"))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.image(&self.image_url(page).await?).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.image(url).await
    }
}

fn site_url(path: &str) -> String {
    format!("{BASE}{path}")
}
