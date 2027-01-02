pub mod filters;
mod html;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, RateLimit, Request, Response};
use url::Url;

use crate::filters::FilterData;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const NAME: &str = "هنتاي سلاير";
const BASE_URL: &str = "https://hentaislayer.net";
const SOURCE_IDS: &[(&str, i64)] = &[("ar", 1_383_489_648_660_567_366)];
const LATEST_KEY: &str = "LatestType";
const LATEST_TITLE: &str = "نوع القائمة الأحدث";
const LATEST_DEFAULT: &str = "manga";
const LATEST_OPTIONS: &[(&str, &str)] = &[
    ("مانجا", "manga"),
    ("مانهوا", "manhwa"),
    ("كوميكس", "comics"),
];

fn encode(url: &str) -> Result<String, SourceError> {
    Url::parse(url)
        .map(String::from)
        .map_err(|error| SourceError::Other(error.to_string()))
}

pub struct HentaiSlayer {
    info: SourceInfo,
    net: Net,
    rate: RateLimit,
    now: Clock,
    latest_type: Mutex<String>,
    filter_data: Mutex<Option<FilterData>>,
}

impl HentaiSlayer {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let id = SOURCE_IDS
            .iter()
            .find(|(code, _)| *code == lang)
            .map_or(0, |(_, id)| *id);
        let info = SourceInfo {
            id,
            name: NAME.into(),
            lang: lang.into(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("{NAME} ({})", lang.to_uppercase()),
            base_url: Some(BASE_URL.into()),
            home_url: Some(BASE_URL.into()),
        };
        Self {
            info,
            net,
            rate: RateLimit::default(),
            now,
            latest_type: Mutex::new(LATEST_DEFAULT.into()),
            filter_data: Mutex::new(None),
        }
    }

    fn cached_filter_data(&self) -> Option<FilterData> {
        self.filter_data.lock().ok().and_then(|guard| guard.clone())
    }

    fn current_latest_type(&self) -> String {
        self.latest_type
            .lock()
            .map_or_else(|_| LATEST_DEFAULT.into(), |guard| guard.clone())
    }

    fn latest_preference(&self) -> Preference {
        Preference::ListPreference {
            key: Some(LATEST_KEY.into()),
            title: Some(LATEST_TITLE.into()),
            summary: Some("%s".into()),
            visible: true,
            enabled: true,
            current_value: Some(self.current_latest_type()),
            default: Some(LATEST_DEFAULT.into()),
            entries: LATEST_OPTIONS
                .iter()
                .map(|(label, _)| (*label).into())
                .collect(),
            entry_values: LATEST_OPTIONS
                .iter()
                .map(|(_, value)| (*value).into())
                .collect(),
        }
    }

    async fn send(&self, mut request: Request) -> Result<Response, SourceError> {
        request.url = encode(&request.url)?;
        if matches!(self.net, Net::Host(_)) {
            self.rate.wait(2, 1);
        }
        self.net.send(request).await?.success()
    }

    async fn fetch(&self, url: String) -> Result<(String, Url), SourceError> {
        let response = self.send(Request::get(url)).await?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((response.text(), base))
    }

    async fn fetch_filter_data(&self) -> Result<FilterData, SourceError> {
        let (text, _) = self.fetch(format!("{BASE_URL}/manga")).await?;
        let data = parse::filter_data(&text)?;
        if let Ok(mut guard) = self.filter_data.lock() {
            *guard = Some(data.clone());
        }
        Ok(data)
    }

    async fn listing(&self, url: String) -> Result<MangasPage, SourceError> {
        let (text, base) = self.fetch(url).await?;
        parse::listing(&text, &base)
    }
}

#[async_trait]
impl Source for HentaiSlayer {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![self.latest_preference()])
    }

    async fn set_preference(
        &self,
        _position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let PrefValue::Text(text) = value
            && LATEST_OPTIONS.iter().any(|(_, option)| *option == text)
            && let Ok(mut guard) = self.latest_type.lock()
        {
            *guard = text;
        }
        Ok(vec![self.latest_preference()])
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let was_loaded = self.cached_filter_data().is_some();
        let data = match self.cached_filter_data() {
            Some(data) => Some(data),
            None => self.fetch_filter_data().await.ok(),
        };
        let loaded = data
            .as_ref()
            .filter(|_| was_loaded)
            .map(filters::loaded)
            .filter(|filters| !filters.is_empty());
        Ok(loaded.unwrap_or_else(filters::unloaded))
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(format!("{BASE_URL}/manga?page={page}")).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let kind = self.current_latest_type();
        self.listing(format!("{BASE_URL}/latest-{kind}?page={page}"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let data = match self.cached_filter_data() {
            Some(data) => Some(data),
            None => self.fetch_filter_data().await.ok(),
        };
        let mut url = Url::parse(&format!("{BASE_URL}/manga"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut query_pairs = url.query_pairs_mut();
            query_pairs.append_pair("title", query.trim());
            for (key, value) in filters::query_pairs(data.as_ref(), filters) {
                query_pairs.append_pair(key, &value);
            }
            if page > 1 {
                query_pairs.append_pair("page", &page.to_string());
            }
        }
        self.listing(url.to_string()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (text, base) = self.fetch(format!("{BASE_URL}{}", manga.url)).await?;
        let origin = base.to_string();
        let now = (self.now)();
        let mut series = parse::series(&text, &base, now)?;
        series.manga.url = manga.url;
        let mut chapters = series.chapters;
        let mut more = series.more;
        let mut number = 1;
        while more {
            number += 1;
            let (text, page_base) = self.fetch(format!("{origin}?page={number}")).await?;
            let (next, has_more) = parse::chapter_page(&text, &page_base, now)?;
            chapters.extend(next);
            more = has_more;
        }
        Ok(MangaUpdate {
            manga: series.manga,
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
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (text, base) = self.fetch(format!("{BASE_URL}{}", chapter.url)).await?;
        parse::pages(&text, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.send(Request::get(url)).await?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.send(Request::get(url)).await?.into_fetched())
    }
}
