mod filters;
mod parse;
mod reader;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo, TriState,
    WebView,
};
use ext_common::{Net, RateLimit, Request, Response};
use scraper::Html;
use tokio::sync::Mutex;
use url::Url;

use crate::filters::GenreOption;
use crate::reader::{CACHE_HOST, PageCache};

pub(crate) const NAME: &str = "DamCoNuong";
const DEFAULT_BASE: &str = "https://damconuong.cafe";
const ID: i64 = 2_680_345_917_627_448_572;
const LOGIN_REQUIRED_MESSAGE: &str =
    "Truyện này cần đăng nhập webview bằng tài khoản phù hợp để xem";

pub struct DamCoNuong {
    info: SourceInfo,
    net: Net,
    webview: Arc<dyn WebView>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    rate: RateLimit,
    base: RwLock<String>,
    genres: Mutex<Option<Vec<GenreOption>>>,
    cache: PageCache,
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
    if segments.next()? != "truyen" {
        return None;
    }
    segments
        .next()
        .filter(|segment| !segment.trim().is_empty())
        .map(str::to_owned)
}

impl DamCoNuong {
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
            cache: PageCache::default(),
        }
    }

    pub(crate) fn base_url(&self) -> String {
        self.base
            .read()
            .map_or_else(|_| DEFAULT_BASE.to_owned(), |guard| guard.clone())
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        if matches!(self.net, Net::Host(_)) {
            self.rate.wait(3, 1);
        }
        self.net.send(request).await
    }

    async fn get_document(&self, url: &str) -> Result<Response, SourceError> {
        self.send(Request::get(url)).await?.success()
    }

    async fn fetch_html_document(&self, url: &str) -> Result<(Html, String), SourceError> {
        let response = self.send(Request::get(url)).await?;
        if response.code == 403 {
            return Err(SourceError::Other(LOGIN_REQUIRED_MESSAGE.into()));
        }
        let page_url = response.url.clone();
        let html_text = response.text();
        let doc = Html::parse_document(&html_text);
        let body_text: String = doc.root_element().text().collect();
        if parse::is_login_required(&body_text) {
            return Err(SourceError::Other(LOGIN_REQUIRED_MESSAGE.into()));
        }
        Ok((doc, page_url))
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
impl Source for DamCoNuong {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}/tim-kiem?sort=-views&page={page}", self.base_url());
        parse::parse_manga_list(&self.get_document(&url).await?)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}/tim-kiem?page={page}", self.base_url());
        parse::parse_manga_list(&self.get_document(&url).await?)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = filters::selected_sort(changes);
        let status = filters::selected_status(changes);
        let search_type = filters::selected_search_type(changes);
        let min_rating = filters::selected_min_rating(changes);
        let is_ai = filters::selected_ai_translation(changes);

        let (accept_genres, reject_genres) = {
            let guard = self.genres.lock().await;
            match guard.as_deref() {
                Some(genres) => (
                    filters::selected_genres(changes, genres, TriState::Include),
                    filters::selected_genres(changes, genres, TriState::Exclude),
                ),
                None => (String::new(), String::new()),
            }
        };

        let mut url = Url::parse(&format!("{}/tim-kiem", self.base_url()))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            if !sort.is_empty() {
                pairs.append_pair("sort", sort);
            }
            if !query.trim().is_empty() {
                pairs.append_pair(&format!("filter[{search_type}]"), query);
            }
            if !status.is_empty() {
                pairs.append_pair("filter[status]", status);
            }
            if !min_rating.is_empty() {
                pairs.append_pair("filter[min_rating]", min_rating);
            }
            if !is_ai.is_empty() {
                pairs.append_pair("filter[is_ai_translated]", is_ai);
            }
            if !accept_genres.is_empty() {
                pairs.append_pair("filter[accept_genres]", &accept_genres);
            }
            if !reject_genres.is_empty() {
                pairs.append_pair("filter[reject_genres]", &reject_genres);
            }
        }
        parse::parse_manga_list(&self.get_document(url.as_str()).await?)
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut cache = self.genres.lock().await;
        if let Some(genres) = cache.as_deref() {
            return Ok(filters::list(Some(genres)));
        }
        let result = filters::list(None);
        if let Ok(response) = self
            .get_document(&format!("{}/tim-kiem", self.base_url()))
            .await
            && let Ok(parsed) = parse::parse_genres(&response.text())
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
        let slug = manga
            .url
            .trim_start_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default();
        let url = format!("{}/truyen/{slug}", self.base_url());
        let (doc, page_url) = self.fetch_html_document(&url).await?;
        let updated_manga = if fetch_details {
            parse::parse_details(&doc, &page_url, &manga.url)?
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            let scanlators = parse::scanlators_from_html(&doc)?;
            parse::parse_chapters(&doc, &page_url, &scanlators, (self.clock)())?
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
        let target = format!("{base}/truyen/{slug}");
        let (doc, page_url) = self.fetch_html_document(&target).await?;
        let manga = parse::parse_details(&doc, &page_url, &format!("/truyen/{slug}"))?;
        Ok(ResolvedResource::Manga {
            manga,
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
        if let Ok(parsed) = Url::parse(url)
            && parsed.host_str() == Some(CACHE_HOST)
        {
            let key = parsed.path().trim_start_matches('/');
            let bytes = self
                .cache
                .get_image(key)
                .await
                .ok_or(SourceError::NotFound)?;
            return Ok(Fetched {
                body: bytes,
                content_type: "image/webp".into(),
            });
        }
        Ok(self
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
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
