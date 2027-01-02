mod filters;
mod parse;
mod reader;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo, WebView,
};
use ext_common::{Net, RateLimit, Request, Response};
use scraper::Html;
use tokio::sync::Mutex;
use url::Url;

use crate::filters::GenreOption;

pub(crate) const NAME: &str = "Dưa Leo Truyện";
const DEFAULT_BASE: &str = "https://dualeotruyenil.com";
const ID: i64 = 1_039_830_224_122_325_226;

pub struct DuaLeoTruyen {
    info: SourceInfo,
    net: Net,
    webview: Arc<dyn WebView>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    rate: RateLimit,
    base: RwLock<String>,
    genres: Mutex<Option<Vec<GenreOption>>>,
}

fn normalize_base(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        DEFAULT_BASE.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn manga_slug(url: &Url, base_url: &str) -> Option<String> {
    let base_host = Url::parse(base_url).ok()?.host_str()?.to_owned();
    if url.host_str()? != base_host {
        return None;
    }
    let mut segments = url.path_segments()?;
    if segments.next()? != "truyen-tranh" {
        return None;
    }
    segments
        .next()
        .filter(|segment| !segment.is_empty())
        .map(str::to_owned)
}

impl DuaLeoTruyen {
    #[must_use]
    pub fn new(
        net: Net,
        webview: Arc<dyn WebView>,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        Self {
            info: SourceInfo {
                id: ID,
                name: NAME.into(),
                lang: "vi".into(),
                display_name: format!("{NAME} (VI)"),
                supports_latest: true,
                is_configurable: true,
                base_url: Some(DEFAULT_BASE.into()),
                home_url: Some(DEFAULT_BASE.into()),
            },
            net,
            webview,
            clock,
            rate: RateLimit::default(),
            base: RwLock::new(DEFAULT_BASE.to_owned()),
            genres: Mutex::new(None),
        }
    }

    pub(crate) fn base_url(&self) -> String {
        self.base
            .read()
            .map_or_else(|_| DEFAULT_BASE.to_owned(), |guard| guard.clone())
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        if matches!(self.net, Net::Host(_)) {
            self.rate.wait(5, 1);
        }
        self.net.send(request).await
    }

    async fn get(&self, url: &str) -> Result<Response, SourceError> {
        self.send(Request::get(url)).await?.success()
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some("overrideBaseUrl".into()),
            title: Some("Tên miền tự chọn".into()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_BASE.into()),
            dialog_title: Some("Tên miền tự chọn".into()),
            dialog_message: Some("Bỏ trống để sử dụng giá trị mặc định".into()),
            text: None,
        }]
    }
}

#[async_trait]
impl Source for DuaLeoTruyen {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}/truyen-tranh-hot?page={page}", self.base_url());
        parse::parse_manga_list(&self.get(&url).await?)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}/truyen-moi-cap-nhat?page={page}", self.base_url());
        parse::parse_manga_list(&self.get(&url).await?)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let mut url = Url::parse(&format!("{}/tim-kiem", self.base_url()))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            url.query_pairs_mut().append_pair("key", query);
            return parse::parse_manga_list(&self.get(url.as_str()).await?);
        }
        let genre_path = {
            let guard = self.genres.lock().await;
            guard
                .as_deref()
                .and_then(|genres| filters::selected_genre(changes, genres))
                .map(str::to_owned)
        };
        if let Some(path) = genre_path {
            let url = format!("{}{path}?page={page}", self.base_url());
            parse::parse_manga_list(&self.get(&url).await?)
        } else {
            self.popular(page).await
        }
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut cache = self.genres.lock().await;
        if let Some(genres) = cache.as_deref() {
            return Ok(filters::list(Some(genres)));
        }
        let result = filters::list(None);
        if let Ok(response) = self.get(&format!("{}/", self.base_url())).await
            && let Ok(parsed) = parse::parse_genres(&response)
        {
            *cache = Some(parsed);
        }
        drop(cache);
        Ok(result)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let url = format!("{}{}", self.base_url(), manga.url);
        let response = self.get(&url).await?;
        let page_url = response.url.clone();
        let doc = Html::parse_document(&response.text());
        let updated_manga = if fetch_details {
            parse::parse_details(&doc, &page_url, &manga.url)?
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            parse::parse_chapters(&doc, &page_url, (self.clock)())?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base_url();
        Ok((
            manga.map(|item| format!("{base}{}", item.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{base}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let base = self.base_url();
        Ok(Url::parse(url)
            .ok()
            .and_then(|parsed| manga_slug(&parsed, &base))
            .is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let base = self.base_url();
        let slug = Url::parse(url)
            .ok()
            .and_then(|parsed| manga_slug(&parsed, &base))
            .ok_or(SourceError::NotFound)?;
        let update = self
            .manga_update(
                SManga {
                    url: format!("/truyen-tranh/{slug}"),
                    ..SManga::default()
                },
                Vec::new(),
                true,
                false,
            )
            .await?;
        Ok(ResolvedResource::Manga {
            manga: update.manga,
            chapter: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.capture_pages(&chapter.url).await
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
            let _sent = tx.send(100).await;
        }
        Ok(image)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url).await?.into_fetched())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        index: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if index == 0
            && let PrefValue::Text(raw) = value
            && let Ok(mut guard) = self.base.write()
        {
            *guard = normalize_base(&raw);
        }
        Ok(self.build_preferences())
    }
}
