mod fetch;
mod parse;
mod reader;
mod scripts;
use fetch::Fetch;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo, WebView,
};

use ext_common::{Net, RateLimit, Request, Response};
use percent_encoding::percent_decode_str;
use url::Url;

const NAME: &str = "Japscan";
const BASE: &str = "https://www.japscan.foo";
pub struct Japscan {
    info: SourceInfo,
    net: Net,
    webview: Arc<dyn WebView>,
    limit: RateLimit,
    show: std::sync::atomic::AtomicBool,
    capture: tokio::sync::Mutex<()>,
}

fn decoded(value: &str) -> std::borrow::Cow<'_, str> {
    percent_decode_str(value).decode_utf8_lossy()
}

impl Japscan {
    #[must_use]
    pub fn new(net: Net, webview: Arc<dyn WebView>) -> Self {
        Self {
            info: SourceInfo {
                id: 11,
                name: NAME.into(),
                lang: "fr".into(),
                display_name: format!("{NAME} (FR)"),
                supports_latest: true,
                is_configurable: true,
                base_url: Some(BASE.into()),
                home_url: Some(format!("{BASE}/mangas/?sort=popular&p=1")),
            },
            net,
            webview,
            limit: RateLimit::default(),
            show: false.into(),
            capture: tokio::sync::Mutex::new(()),
        }
    }

    async fn get(&self, url: &str, kind: Fetch) -> Result<Response, SourceError> {
        self.send(kind.request(url, BASE)?).await?.success()
    }

    async fn send(&self, req: Request) -> Result<Response, SourceError> {
        if matches!(self.net, Net::Host(_)) {
            self.limit.wait(1, 2);
        }
        self.net.send(req).await
    }

    async fn details(&self, manga: SManga) -> Result<MangaUpdate, SourceError> {
        let response = self
            .get(&format!("{BASE}{}", manga.url), Fetch::Document)
            .await?;
        parse::update(
            manga,
            &response,
            self.show.load(std::sync::atomic::Ordering::Relaxed),
        )
    }

    async fn by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Some(path) = manga_path(url) else {
            return Ok(None);
        };
        let update = self
            .details(SManga {
                url: path,
                ..SManga::default()
            })
            .await?;
        Ok(Some(update.manga))
    }
}

#[async_trait]
impl Source for Japscan {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "popular").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "updated").await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![])
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query = query.trim();
        if query.is_empty() {
            return self.popular(page).await;
        }
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(MangasPage {
                mangas: self.by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("search", query)
            .finish();
        let req = Request::post(format!("{BASE}/ls/"), body.into_bytes())
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Origin", BASE)
            .header("Accept", "*/*")
            .header("Referer", format!("{BASE}/"))
            .header("Sec-Fetch-Site", "same-origin")
            .header("Sec-Fetch-Mode", "cors")
            .header("Sec-Fetch-Dest", "empty")
            .header("Priority", "u=1, i");
        let results: Vec<SearchResult> =
            serde_json::from_slice(&self.send(req).await?.success()?.body)
                .map_err(|e| SourceError::Other(e.to_string()))?;
        Ok(MangasPage {
            mangas: results
                .into_iter()
                .map(|r| SManga {
                    url: r.url,
                    title: Some(r.name),
                    thumbnail_url: r.image.map(|img| format!("{BASE}{img}")),
                    ..SManga::default()
                })
                .collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _: Vec<SChapter>,
        _: bool,
        _: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.details(manga).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| format!("{BASE}{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{BASE}{}", c.url)))
                .collect(),
        ))
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(Url::parse(url).is_ok_and(|url| manga_path(&url).is_some()))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let url = Url::parse(url).map_err(|_error| SourceError::NotFound)?;
        let manga = self.by_url(&url).await?.ok_or(SourceError::NotFound)?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.pages(&chapter.url).await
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
        let image = if let Some((kind, data)) = url
            .strip_prefix("data:image/")
            .and_then(|s| s.split_once(";base64,"))
        {
            use base64::Engine;
            Fetched {
                content_type: format!("image/{kind}"),
                body: base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .map_err(|e| SourceError::Other(e.to_string()))?,
            }
        } else {
            self.fetch_thumbnail(&url).await?
        };
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(image)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url, Fetch::Image).await?.into_fetched())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let current = if self.show.load(std::sync::atomic::Ordering::Relaxed) {
            "show"
        } else {
            "hide"
        };
        let title = r#"Les chapitres en Anglais ou non traduit sont upload en tant que " Spoilers " sur Japscan"#;
        let pref = Preference::ListPreference {
            key: Some("JAPSCAN_SPOILER_CHAPTERS".into()),
            title: Some(title.into()),
            summary: Some("%s".into()),
            visible: true,
            enabled: true,
            current_value: Some(current.into()),
            default: Some("hide".into()),
            entries: vec![
                "Montrer uniquement les chapitres traduit en Français".into(),
                "Montrer les chapitres spoiler".into(),
            ],
            entry_values: vec!["hide".into(), "show".into()],
        };
        Ok(vec![pref])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0, PrefValue::Text(value)) = (position, value) {
            self.show
                .store(value != "hide", std::sync::atomic::Ordering::Relaxed);
        }
        self.preferences().await
    }
}

#[derive(serde::Deserialize)]
struct SearchResult {
    url: String,
    name: String,
    image: Option<String>,
}

fn kind(s: &str) -> bool {
    matches!(s, "manga" | "manhua" | "manhwa" | "bd" | "comic")
}

fn manga_path(url: &Url) -> Option<String> {
    if url.host_str()? != "www.japscan.foo" || !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let mut parts = url.path_segments()?.filter(|p| !p.is_empty()).map(decoded);
    let first = parts.next()?;
    kind(&first).then_some(format!("/{first}/{}/", parts.next()?))
}

impl Japscan {
    async fn list(&self, page: i32, sort: &str) -> Result<MangasPage, SourceError> {
        parse::list(
            &self
                .get(
                    &format!("{BASE}/mangas/?sort={sort}&p={page}"),
                    Fetch::Document,
                )
                .await?,
        )
    }
}
