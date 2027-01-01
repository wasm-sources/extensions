use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

mod parse;
mod search;
#[cfg(target_arch = "wasm32")]
mod wasm;

const BASE: &str = "https://hentairead.com";
const ID: i64 = 2_299_981_010_822_511_979;

pub struct HentaiRead {
    info: SourceInfo,
    net: Net,
    collections: AtomicBool,
}

fn error(message: impl Into<String>) -> SourceError {
    SourceError::Other(message.into())
}

fn absolute(path: &str) -> String {
    if path.starts_with("http") {
        path.to_owned()
    } else {
        format!("{BASE}{path}")
    }
}

impl HentaiRead {
    #[must_use]
    pub fn new(net: Net) -> Self {
        Self {
            info: SourceInfo {
                id: ID,
                name: "HentaiRead".into(),
                lang: "en".into(),
                supports_latest: true,
                is_configurable: true,
                display_name: "HentaiRead (EN)".into(),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
            net,
            collections: AtomicBool::new(true),
        }
    }

    async fn document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&String::from_utf8_lossy(&response.body));
        let base = Url::parse(&response.url)
            .or_else(|_| Url::parse(url))
            .map_err(|err| error(err.to_string()))?;
        let base = parse::first(doc.root_element(), "base[href]")?
            .and_then(|el| el.attr("href"))
            .and_then(|href| base.join(href).ok())
            .unwrap_or(base);
        Ok((doc, base))
    }

    async fn listing(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.document(url).await?;
        parse::listing(doc.root_element(), &base)
    }

    async fn browse(&self, page: i32, sort: &str) -> Result<MangasPage, SourceError> {
        let path = if page == 1 {
            String::new()
        } else {
            format!("page/{page}/")
        };
        self.listing(&format!("{BASE}/hentai/{path}?sortby={sort}"))
            .await
    }
}

#[async_trait]
impl Source for HentaiRead {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(search::filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::SwitchPreference {
            key: Some("pref_show_collections".into()),
            title: Some("Show Collections".into()),
            summary: Some("Show collection of related chapters".into()),
            visible: true,
            enabled: true,
            current_value: Some(self.collections.load(Ordering::Relaxed)),
            default: true,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(value) = value
        {
            self.collections.store(value, Ordering::Relaxed);
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "views").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "new").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = search::url(&self.net, page, query, filters).await?;
        self.listing(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.document(&absolute(&manga.url)).await?;
        let root = doc.root_element();
        let details = parse::details(root, manga.url)?;
        let show = self.collections.load(Ordering::Relaxed);
        let chapters = parse::chapters(root, &base, &details, show, fetch_chapters, chapters)?;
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
            manga.map(|manga| absolute(&manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(absolute(&chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{}english/p/1/", absolute(&chapter.url));
        let (doc, _) = self.document(&url).await?;
        parse::pages(doc.root_element())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| error("missing image URL"))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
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
