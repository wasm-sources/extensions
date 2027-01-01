mod archive;
mod filters;
mod network;
#[cfg(test)]
mod tests;
#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::{
    Net, RateLimit,
    api::{
        Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
        ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo, WebView,
    },
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tokio::sync::Mutex;
use url::Url;

const NAME: &str = "SpyFakku";
const BASES: [&str; 3] = [
    "https://hentalk.pw",
    "https://fakku.cc",
    "https://fakkuonion.airdns.org:4096",
];
const HOSTS: [&str; 3] = ["hentalk.pw", "fakku.cc", "fakkuonion.airdns.org"];

pub struct SpyFakku {
    info: SourceInfo,
    net: Net,
    view: Arc<dyn WebView>,
    limit: RateLimit,
    challenge: Mutex<()>,
    mirror: AtomicUsize,
    full: AtomicBool,
}
impl SpyFakku {
    #[must_use]
    pub fn new(net: Net, view: Arc<dyn WebView>) -> Self {
        Self {
            info: SourceInfo {
                id: 6_202_325_652_827_735_606,
                name: NAME.into(),
                lang: "en".into(),
                display_name: "SpyFakku (EN)".into(),
                supports_latest: true,
                is_configurable: true,
                base_url: Some(BASES[0].into()),
                home_url: Some(BASES[0].into()),
            },
            net,
            view,
            limit: RateLimit::default(),
            challenge: Mutex::new(()),
            mirror: 0.into(),
            full: false.into(),
        }
    }
    fn base(&self) -> &'static str {
        BASES
            .get(self.mirror.load(Ordering::Relaxed))
            .unwrap_or(&BASES[0])
    }
    fn full_title(&self) -> bool {
        self.full.load(Ordering::Relaxed)
    }
}

fn supported(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some_and(|host| HOSTS.contains(&host))
        && url
            .path()
            .split('/')
            .filter(|s| !s.trim().is_empty())
            .count()
            >= 2
}

#[async_trait]
impl Source for SpyFakku {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.library(&format!("sort=released_at&page={page}")).await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.library(&format!("sort=created_at&page={page}")).await
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filters())
    }
    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = if supported(&url) {
                vec![self.details(url.path()).await?.manga]
            } else {
                vec![]
            };
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        self.library(&filters::search(page, query, changes)).await
    }
    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(Url::parse(url).is_ok_and(|url| supported(&url)))
    }
    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let url = Url::parse(url)
            .ok()
            .filter(supported)
            .ok_or(SourceError::NotFound)?;
        Ok(ResolvedResource::Manga {
            manga: self.details(url.path()).await?.manga,
            chapter: None,
        })
    }
    async fn manga_update(
        &self,
        manga: SManga,
        _: Vec<SChapter>,
        _: bool,
        _: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.details(&manga.url).await
    }
    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base();
        let link = |s: &str| format!("{base}{}", s.split('?').next().unwrap_or_default());
        Ok((
            manga.map(|m| link(&m.url)),
            chapters.iter().map(|c| Some(link(&c.url))).collect(),
        ))
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (pages, hash) = if let Some((_, params)) = chapter.url.split_once('?') {
            let (count, hash) = params.split_once("&hash=").ok_or(SourceError::NotFound)?;
            (
                count
                    .parse::<i32>()
                    .map_err(|_error| SourceError::NotFound)?,
                hash.to_owned(),
            )
        } else {
            let archive = self.archive(&chapter.url, "page list").await?;
            (archive.pages, archive.hash)
        };
        Ok((0..pages)
            .map(|index| Page {
                index,
                image_url: Some(format!("http://127.0.0.1/image/{hash}/{}", index + 1)),
                ..Page::default()
            })
            .collect())
    }
    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }
    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let image = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(image)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        let url = Url::parse(url).map_err(|_error| SourceError::NotFound)?;
        let target = if url.host_str() == Some("127.0.0.1") {
            format!("{}{}", self.base(), &url[url::Position::BeforePath..])
        } else {
            url.into()
        };
        Ok(self.get(&target, true).await?.success()?.into_fetched())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![
            Preference::ListPreference {
                key: Some("preferred_mirror".into()),
                title: Some("Preferred Mirror".into()),
                summary: Some("%s".into()),
                visible: true,
                enabled: true,
                current_value: Some(self.mirror.load(Ordering::Relaxed).to_string()),
                default: Some("0".into()),
                entries: HOSTS.map(str::to_owned).into(),
                entry_values: (0..BASES.len()).map(|i| i.to_string()).collect(),
            },
            Preference::SwitchPreference {
                key: Some("display_full_title".into()),
                title: Some("Display Full Title".into()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: Some(self.full_title()),
                default: false,
            },
        ])
    }
    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        match (position, value) {
            (0, PrefValue::Text(value)) => {
                if let Some(i) = value
                    .parse::<usize>()
                    .ok()
                    .filter(|i| *i < BASES.len())
                    .or_else(|| BASES.iter().position(|base| *base == value))
                {
                    self.mirror.store(i, Ordering::Relaxed);
                }
            }
            (1, PrefValue::Bool(value)) => self.full.store(value, Ordering::Relaxed),
            _ => {}
        }
        self.preferences().await
    }
}
