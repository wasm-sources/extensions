use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

mod parse;
pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use sites::Site;

const ORDERS: [(&str, &str); 4] = [
    ("A-Z", "default"),
    ("Updated", "updated"),
    ("New", "published"),
    ("Views", "view"),
];

pub struct ColorlibAnime {
    info: SourceInfo,
    site: Site,
    net: Net,
    dispatches: Mutex<VecDeque<Instant>>,
}

impl ColorlibAnime {
    #[must_use]
    pub fn new(site: Site, net: Net) -> Self {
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
            info,
            site,
            net,
            dispatches: Mutex::default(),
        }
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        if matches!(self.net, Net::Host(_)) {
            self.wait_for_slot()?;
        }
        self.net.send(request).await
    }

    fn wait_for_slot(&self) -> Result<(), SourceError> {
        let period = Duration::from_secs(1);
        loop {
            let wait = {
                let mut dispatches = self
                    .dispatches
                    .lock()
                    .map_err(|_error| SourceError::Other("rate limiter unavailable".to_owned()))?;
                let now = Instant::now();
                while dispatches
                    .front()
                    .is_some_and(|first| now.duration_since(*first) >= period)
                {
                    dispatches.pop_front();
                }
                if dispatches.len() < 3 {
                    dispatches.push_back(now);
                    return Ok(());
                }
                dispatches
                    .front()
                    .map(|first| period.saturating_sub(now.duration_since(*first)))
            };
            if let Some(wait) = wait {
                std::thread::sleep(wait);
            }
        }
    }

    fn web_url(&self, path: &str) -> String {
        format!("{}{path}", self.site.base_url)
    }

    async fn document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = parse::url(&response.url)?;
        let base = doc
            .select(&parse::selector("base[href]")?)
            .next()
            .and_then(|el| el.attr("href"))
            .and_then(|href| base.join(href).ok())
            .unwrap_or(base);
        Ok((doc, base))
    }

    async fn listing(
        &self,
        page: i32,
        query: &str,
        order: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut url = parse::url(&self.web_url("/manga"))?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("sort", order)
            .append_pair("search", query);
        let url = url.as_str().replace('+', "%20");
        let (doc, base) = self.document(url).await?;
        parse::listing(&doc, &base)
    }

    async fn by_url(&self, url: Url) -> Result<MangasPage, SourceError> {
        let base = parse::url(&self.site.base_url)?;
        if url.host_str() != base.host_str()
            || url.path_segments().and_then(|mut segments| segments.next()) != Some("manga")
        {
            return Ok(MangasPage::default());
        }
        let (doc, base) = self.document(url.to_string()).await?;
        let manga = parse::details(&doc, &base)?.map(|mut manga| {
            url.path().clone_into(&mut manga.url);
            manga
        });
        Ok(MangasPage {
            mangas: manga.into_iter().collect(),
            has_next_page: false,
        })
    }

    async fn fetch(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for ColorlibAnime {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Order By".to_owned(),
            values: ORDERS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(page, "", ORDERS[0].1).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(page, "", ORDERS[1].1).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return self.by_url(url).await;
        }
        let order = filters
            .iter()
            .find(|filter| filter.position == 0)
            .and_then(|filter| filter.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|state| ORDERS.get(state))
            .map_or(ORDERS[0].1, |(_, order)| *order);
        self.listing(page, query, order).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        details: bool,
        chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !details && !chapters_requested {
            return Err(SourceError::Other(
                "getMangaUpdate called with nothing to fetch".to_owned(),
            ));
        }
        let (doc, base) = self.document(self.web_url(&manga.url)).await?;
        Ok(MangaUpdate {
            manga: parse::details(&doc, &base)?.unwrap_or(manga),
            chapters: parse::chapters(&doc, &base)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| self.web_url(&manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(self.web_url(&chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.document(self.web_url(&chapter.url)).await?;
        parse::pages(&doc, &base)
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
        let fetched = self.fetch(&self.image_url(page).await?).await?;
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch(url).await
    }
}
