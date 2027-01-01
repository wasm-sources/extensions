mod browse;
mod parse;
mod reader;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests;
#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo, WebView,
};
use ext_common::{Net, RateLimit, Request, Response};
use std::sync::Arc;
use tokio::sync::{Mutex, OnceCell};
use url::Url;

const BASE: &str = "https://2tencb.pro";
const NAME: &str = "CBHentai";
const HUB: &str = "https://2tencb.com/";

pub struct HentaiCube {
    info: SourceInfo,
    net: Net,
    view: Arc<dyn WebView>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    renewed: Mutex<Option<reader::Renewed>>,
    custom: Mutex<String>,
    discovered: OnceCell<String>,
    genres: OnceCell<Vec<parse::GenreRoute>>,
    limit: RateLimit,
}

fn error(e: impl Into<String>) -> SourceError {
    SourceError::Other(e.into())
}

fn stored_path(m: &SManga) -> Option<&str> {
    m.memo
        .get("path")
        .and_then(|p| p.as_str())
        .filter(|p| *p != "/")
}

fn post_id(m: &SManga) -> Option<&str> {
    if m.url.chars().all(char::is_numeric) {
        Some(&m.url)
    } else {
        m.memo.get("id")?.as_str()
    }
}

fn post_url(base: &str, id: &str) -> String {
    format!("{base}/?post_type=wp-manga&p={id}")
}

fn manga_url(base: &str, m: &SManga) -> Result<String, SourceError> {
    if let Some(path) =
        stored_path(m).or_else(|| (!m.url.chars().all(char::is_numeric)).then_some(&m.url))
    {
        return Url::parse(base)
            .and_then(|u| u.join(path))
            .map(Into::into)
            .map_err(|e| error(e.to_string()));
    }
    Ok(post_url(base, &m.url))
}

fn chapter_url(base: &str, c: &SChapter) -> Result<String, SourceError> {
    let path = c
        .memo
        .get("mangaPath")
        .and_then(|p| p.as_str())
        .filter(|_| !c.url.contains('/'))
        .ok_or_else(|| error("Refresh the chapter list."))?;
    Ok(format!("{base}{}/{}/", path.trim_end_matches('/'), c.url))
}

impl HentaiCube {
    #[must_use]
    pub fn new(
        net: Net,
        view: Arc<dyn WebView>,
        now: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Self {
        Self {
            info: SourceInfo {
                id: 823_638_192_569_572_166,
                name: NAME.into(),
                lang: "vi".into(),
                display_name: format!("{NAME} (VI)"),
                supports_latest: true,
                is_configurable: true,
                base_url: Some(BASE.into()),
                home_url: Some(format!("{BASE}/read/?m_orderby=views")),
            },
            net,
            view,
            now: Arc::new(now),
            renewed: Mutex::default(),
            custom: Mutex::default(),
            discovered: OnceCell::new(),
            genres: OnceCell::new(),
            limit: RateLimit::default(),
        }
    }

    async fn base(&self) -> String {
        let custom = self.custom.lock().await.clone();
        if !custom.is_empty() {
            return custom;
        }
        self.discovered
            .get_or_init(|| async {
                let Ok(r) = self.net.send(Request::get(HUB)).await else {
                    return BASE.into();
                };
                let Some(location) = r
                    .header("Location")
                    .or_else(|| (r.url != HUB).then_some(r.url.as_str()))
                else {
                    return BASE.into();
                };
                Url::parse(location)
                    .ok()
                    .filter(|u| {
                        matches!(u.scheme(), "https" | "http")
                            && u.host_str()
                                .and_then(|h| h.rsplit_once('.'))
                                .is_some_and(|(site, _)| site == "2tencb")
                    })
                    .map_or_else(|| BASE.into(), |u| u.origin().ascii_serialization())
            })
            .await
            .clone()
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        if matches!(self.net, Net::Host(_))
            && let Ok(url) = Url::parse(&request.url)
            && !url.path().starts_with("/wp-content/")
            && url.host_str()
                == Url::parse(&self.base().await)
                    .ok()
                    .as_ref()
                    .and_then(Url::host_str)
        {
            self.limit.wait(3, 1);
        }
        self.net.send(request).await
    }

    async fn document(&self, url: &str) -> Result<Response, SourceError> {
        self.send(
            Request::get(url)
                .header("Referer", format!("{}/", self.base().await))
                .header("Sec-Fetch-Dest", "document")
                .header("Sec-Fetch-Mode", "navigate")
                .header(
                    "Accept",
                    "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
                ),
        )
        .await
    }

    async fn post(
        &self,
        url: String,
        body: String,
        referer: &str,
    ) -> Result<Response, SourceError> {
        self.send(
            Request::post(url, body.into_bytes())
                .header("Content-Type", "application/x-www-form-urlencoded")
                .header("X-Requested-With", "XMLHttpRequest")
                .header("Referer", referer)
                .header("Origin", self.base().await),
        )
        .await
    }

    async fn chapters(&self, base: &str, path: &str) -> Result<Vec<SChapter>, SourceError> {
        let referer = format!("{base}{path}");
        let mut result: Vec<SChapter> = Vec::new();
        for page in 1.. {
            let endpoint = format!("{}/ajax/chapters/?t={page}", referer.trim_end_matches('/'));
            let response = self.post(endpoint, String::new(), &referer).await?;
            if response.code == 404 {
                break;
            }
            let batch = parse::chapters(&response.success()?, path, (self.now)())?;
            if batch.is_empty() || batch.last().map(|c| &c.url) == result.last().map(|c| &c.url) {
                break;
            }
            result.extend(batch);
        }
        Ok(result)
    }

    async fn details(&self, base: &str, m: &SManga) -> Result<SManga, SourceError> {
        let url = manga_url(base, m)?;
        let mut response = self.document(&url).await?;
        if (!response.is_success() || response.url != url)
            && (stored_path(m).is_some() || !m.url.chars().all(char::is_numeric))
        {
            let id = post_id(m)
                .map(str::to_owned)
                .or_else(|| parse::id(&response))
                .ok_or(SourceError::NotFound)?;
            response = self.document(&post_url(base, &id)).await?;
        }
        parse::details(&response.success()?, post_id(m), Some(&m.url))
    }

    async fn by_url(&self, url: &Url) -> Result<SManga, SourceError> {
        let base = self.base().await;
        if !same_host(&base, url) {
            return Err(SourceError::NotFound);
        }
        let mut response = self.document(url.as_str()).await?.success()?;
        if parse::reading(&response) {
            let id = parse::id(&response).ok_or(SourceError::NotFound)?;
            response = self
                .send(Request::get(post_url(&base, &id)).header("Referer", url.as_str()))
                .await?
                .success()?;
        }
        parse::details(&response, None, None)
    }
}

fn same_host(base: &str, url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && Url::parse(base).is_ok_and(|b| b.host_str() == url.host_str())
}

#[async_trait]
impl Source for HentaiCube {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.ajax_list(page, &browse::Browse::Popular, "", &[], false)
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.ajax_list(page, &browse::Browse::Latest, "", &[], false)
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = match self.by_url(&url).await {
                Ok(m) => vec![m],
                Err(SourceError::NotFound) => vec![],
                Err(e) => return Err(e),
            };
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let query = query
            .replace('–', "-")
            .replace('’', "'")
            .replace(['“', '”'], "\"")
            .replace('…', "...");
        let mut result = self
            .ajax_list(page, &browse::Browse::Search, &query, filters, false)
            .await?;
        if !query.trim().is_empty() {
            let alt = self
                .ajax_list(page, &browse::Browse::Search, &query, filters, true)
                .await?;
            result.has_next_page |= alt.has_next_page;
            result.mangas.extend(alt.mangas);
            let mut seen = std::collections::HashSet::new();
            result.mangas.retain(|m| seen.insert(m.url.clone()));
        }
        Ok(result)
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.build_filters().await)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let title = "Tên miền tự chọn";
        let value = self.base().await;
        Ok(vec![Preference::EditTextPreference {
            key: Some("overrideBaseUrl".into()),
            title: Some(title.into()),
            summary: Some(value.clone()),
            visible: true,
            enabled: true,
            current_value: Some(value),
            default: Some(BASE.into()),
            dialog_title: Some(title.into()),
            dialog_message: Some("Bỏ trống để sử dụng giá trị mặc định".into()),
            text: None,
        }])
    }

    async fn set_preference(
        &self,
        index: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0, PrefValue::Text(v)) = (index, value) {
            v.trim()
                .trim_end_matches('/')
                .clone_into(&mut *self.custom.lock().await);
        }
        self.preferences().await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        mut chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(error("Nothing to fetch"));
        }
        let base = self.base().await;
        if fetch_details || stored_path(&manga).is_none() || post_id(&manga).is_none() {
            manga = self.details(&base, &manga).await?;
        }
        if fetch_chapters {
            chapters = self
                .chapters(&base, stored_path(&manga).ok_or(SourceError::NotFound)?)
                .await?;
        }
        manga.initialized = true;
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
        let base = self.base().await;
        Ok((
            manga.and_then(|m| manga_url(&base, m).ok()),
            chapters
                .iter()
                .map(|c| chapter_url(&base, c).ok())
                .collect(),
        ))
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let base = self.base().await;
        Ok(Url::parse(url).is_ok_and(|u| {
            same_host(&base, &u)
                && (u
                    .path()
                    .strip_prefix("/read/")
                    .is_some_and(|s| !s.is_empty())
                    || u.query_pairs().any(|(k, _)| k == "p"))
        }))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let manga = self
            .by_url(&Url::parse(url).map_err(|_error| SourceError::NotFound)?)
            .await?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = chapter_url(&self.base().await, chapter)?;
        Ok(self
            .images(&url)
            .await?
            .into_iter()
            .enumerate()
            .map(|(i, image)| Page {
                index: i32::try_from(i).unwrap_or(i32::MAX),
                url: url.clone(),
                image_url: Some(image),
                music_key: None,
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
        let image = self
            .download(&self.image_url(page).await?, &page.url)
            .await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(image)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.image(url, &format!("{}/", self.base().await))
            .await?
            .success()
            .map(Response::into_fetched)
    }
}
