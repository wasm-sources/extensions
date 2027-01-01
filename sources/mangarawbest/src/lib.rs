mod parse;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, InterceptRule, MangaUpdate, MangasPage, OpenOptions, Page,
    PrefValue, Preference, ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError,
    SourceInfo, WaitUntil, WebView,
};
use ext_common::webview::with_session;
use ext_common::{Net, Request, Response};
use percent_encoding::percent_decode_str;
use url::Url;

const NAME: &str = "Mangaraw.best";
const BASE: &str = "https://mangaraw.best";
const SORT: &[(&str, &str); 8] = &[
    ("最多視聴", "-views"),
    ("更新日", "-updated_at"),
    ("作成日", "-created_at"),
    ("最古", "created_at"),
    ("視聴回数(日)", "-views_day"),
    ("視聴回数(週)", "-views_week"),
    ("A-Z", "name"),
    ("Z-A", "-name"),
];
const STATUS: &[(&str, &str); 3] = &[("すべて", "2,1"), ("進行中", "2"), ("完了", "1")];

const PAGES_SCRIPT: &str = "(function () {
    var images = document.querySelectorAll('#chapter-pages img[data-original]');
    if (images.length) return Array.from(images, function (image) { return image.getAttribute('data-original'); });
    return document.querySelector('[data-cipher-error]:not([hidden])') ? 'error' : null;
})()";

pub struct MangarawBest {
    info: SourceInfo,
    net: Net,
    webview: Arc<dyn WebView>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
}

fn selection(
    filters: &[FilterChange],
    index: i32,
    values: &[(&str, &'static str)],
) -> &'static str {
    filters
        .iter()
        .find(|change| change.position == index)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|state| values.get(state))
        .or_else(|| values.first())
        .map_or("", |pair| pair.1)
}

fn decoded(value: &str) -> std::borrow::Cow<'_, str> {
    percent_decode_str(value).decode_utf8_lossy()
}

fn manga_path(url: &Url) -> Option<String> {
    if url.host_str()? != "mangaraw.best" || !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let mut parts = url.path_segments()?;
    if !matches!(decoded(parts.next()?).as_ref(), "manga" | "raw") {
        return None;
    }
    let slug = parts.next().filter(|slug| !slug.is_empty())?;
    Some(format!("/raw/{}", decoded(slug)))
}

enum Fetch {
    Document,
    Image,
}

impl Fetch {
    fn request(&self, url: &str) -> Result<Request, SourceError> {
        let url = Url::parse(url).map_err(|e| SourceError::Other(e.to_string()))?;
        let request = Request::get(url.as_str());
        let request = match self {
            Self::Document => request
                .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7")
                .header("Upgrade-Insecure-Requests", "1")
                .header("Priority", "u=0, i"),
            Self::Image => request
                .header("Accept", "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8")
                .header("Priority", "i"),
        };
        if url.scheme() != "https" {
            return Ok(request);
        }
        let site = match url.host_str() {
            Some("mangaraw.best") if url.port().is_none() => "same-origin",
            Some(host) if host == "mangaraw.best" || host.ends_with(".mangaraw.best") => {
                "same-site"
            }
            _ => "cross-site",
        };
        let request = request
            .header("Referer", format!("{BASE}/"))
            .header("Sec-Fetch-Site", site);
        Ok(match self {
            Self::Document => request
                .header("Sec-Fetch-Dest", "document")
                .header("Sec-Fetch-Mode", "navigate")
                .header("Sec-Fetch-User", "?1"),
            Self::Image => {
                let request = request
                    .header("Sec-Fetch-Dest", "image")
                    .header("Sec-Fetch-Mode", "no-cors");
                if site == "cross-site" {
                    request.header("Sec-Fetch-Storage-Access", "active")
                } else {
                    request
                }
            }
        })
    }
}

fn offsite_rule() -> InterceptRule {
    let host = "mangaraw.best";
    let mismatches = host
        .char_indices()
        .map(|(i, c)| format!("{}[^{c}]", regex::escape(&host[..i])))
        .collect::<Vec<_>>()
        .join("|");
    InterceptRule::block_regex(format!(
        r"^https?://(?:{mismatches}|{}[^/:])",
        regex::escape(host)
    ))
}

impl MangarawBest {
    #[must_use]
    pub fn new(
        net: Net,
        webview: Arc<dyn WebView>,
        now: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Self {
        Self {
            info: SourceInfo {
                id: 5_626_323_664_838_879_030,
                name: NAME.into(),
                lang: "ja".into(),
                display_name: format!("{NAME} (JA)"),
                supports_latest: true,
                is_configurable: false,
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
            net,
            webview,
            now: Arc::new(now),
        }
    }

    async fn get(&self, url: &str, kind: Fetch) -> Result<Response, SourceError> {
        self.net.send(kind.request(url)?).await?.success()
    }

    async fn list(
        &self,
        page: i32,
        query: &str,
        sort: &str,
        status: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE}/manga-list"))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        url.query_pairs_mut().append_pair("sort", sort);
        if !query.is_empty() {
            url.query_pairs_mut().append_pair("filter[name]", query);
        }
        url.query_pairs_mut()
            .append_pair("filter[status]", status)
            .append_pair("page", &page.to_string());
        parse::list(
            &self
                .get(&url.as_str().replace('+', "%20"), Fetch::Document)
                .await?,
        )
    }

    async fn details(&self, manga: SManga) -> Result<MangaUpdate, SourceError> {
        let response = self
            .get(&format!("{BASE}{}", manga.url), Fetch::Document)
            .await?;
        parse::update(manga, &response, (self.now)())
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
impl Source for MangarawBest {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "", SORT[0].1, STATUS[0].1).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "", SORT[1].1, STATUS[0].1).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query = query.trim();
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(MangasPage {
                mangas: self.by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        self.list(
            page,
            query,
            selection(filters, 0, SORT),
            selection(filters, 1, STATUS),
        )
        .await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok([("並び替え", SORT.as_slice()), ("状態", STATUS)]
            .into_iter()
            .map(|(name, options)| Filter::Select {
                name: name.into(),
                values: options.iter().map(|(label, _)| (*label).into()).collect(),
                default: 0,
            })
            .collect())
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
        let options = OpenOptions::default().block_images(true);
        let timeout = options.timeout_ms;
        let url = format!("{BASE}{}", chapter.url);
        let result = with_session(self.webview.as_ref(), options, |session| async move {
            session.add_intercept_rule(offsite_rule()).await?;
            session.goto(&url, &[], WaitUntil::DomContentLoaded).await?;
            session.wait_for_js(PAGES_SCRIPT, timeout).await
        })
        .await?;
        if matches!(result.as_str(), "\"error\"" | "error") {
            return Err(SourceError::Other(
                "The site could not load this chapter's pages".into(),
            ));
        }
        let images: Vec<String> = serde_json::from_str(&result)
            .map_err(|e| SourceError::Other(format!("Invalid reader page list: {e}")))?;
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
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
        let image = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(image)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url, Fetch::Image).await?.into_fetched())
    }

    async fn set_preference(&self, _: usize, _: PrefValue) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}
