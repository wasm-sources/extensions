mod captcha;
mod parse;
mod reader;
mod settings;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo, WebView,
};
use ext_common::{Net, RateLimit, Request, Response};
use regex::Regex;
use settings::Settings;
use std::sync::{Arc, Mutex, MutexGuard};
use url::Url;

const BASE: &str = "https://www.bilimanga.net";
const HOST: &str = "www.bilimanga.net";
const NAME: &str = "嗶哩漫畫";
fn other(e: impl std::fmt::Display) -> SourceError {
    SourceError::Other(e.to_string())
}
fn manga_id(path: &str) -> Option<&str> {
    let id = path.strip_prefix("/detail/")?.strip_suffix(".html")?;
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then_some(id)
}
fn accepts(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host_str() == Some(HOST)
        && manga_id(url.path()).is_some()
}

pub struct BiliManga {
    info: SourceInfo,
    net: Net,
    webview: Arc<dyn WebView>,
    settings: Mutex<Settings>,
    site: RateLimit,
    external: RateLimit,
}

impl BiliManga {
    #[must_use]
    pub fn new(net: Net, webview: Arc<dyn WebView>) -> Self {
        Self {
            info: SourceInfo {
                id: 7_289_707_411_592_168_382,
                name: NAME.into(),
                lang: "zh".into(),
                display_name: format!("{NAME} (ZH)"),
                supports_latest: true,
                is_configurable: true,
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
            net,
            webview,
            settings: Mutex::default(),
            site: RateLimit::default(),
            external: RateLimit::default(),
        }
    }
    fn settings(&self) -> MutexGuard<'_, Settings> {
        self.settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn send(
        &self,
        mut req: Request,
        image: bool,
        referer: &str,
    ) -> Result<Response, SourceError> {
        let url = Url::parse(&req.url).map_err(other)?;
        let local = url.host_str() == Some(HOST);
        if matches!(self.net, Net::Host(_)) {
            if !local {
                self.external.wait(10, 15);
            } else if !url.path().starts_with("/files/") {
                self.site.wait(10, 10);
            }
        }
        if local {
            req = req.header("Cookie", "night=1");
        }
        req = req
            .header(
                "Referer",
                if local {
                    referer
                } else {
                    "https://www.bilimanga.net/"
                },
            )
            .header(
                "Sec-Fetch-Site",
                if local { "same-origin" } else { "cross-site" },
            );
        req = if image {
            req.header(
                "Accept",
                "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8",
            )
            .header("Priority", "i")
            .header("Sec-Fetch-Dest", "image")
            .header("Sec-Fetch-Mode", "no-cors")
        } else {
            req.header("Accept","text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7")
                .header("Upgrade-Insecure-Requests","1")
                .header("Priority","u=0, i")
                .header("Sec-Fetch-Dest","document")
                .header("Sec-Fetch-Mode","navigate")
                .header("Sec-Fetch-User","?1")
        };
        self.net.send(req).await?.success()
    }

    async fn document(&self, url: &str) -> Result<Response, SourceError> {
        self.send(Request::get(url), false, &format!("{BASE}/"))
            .await
    }

    async fn search_document(&self, url: &Url) -> Result<Response, SourceError> {
        let mut response = self.document(url.as_str()).await?;
        let solve = self.settings().solve;
        for attempt in 0..=3 {
            let base = Url::parse(&response.url).map_err(other)?;
            let Some(mut challenge) = captcha::challenge(&response.text(), &base)? else {
                return Ok(response);
            };
            if !solve {
                return Err(other(
                    "請在 WebView 中搜尋一次並輸入驗證碼，或在擴充功能設定中開啟「自動輸入搜尋驗證碼」",
                ));
            }
            if attempt == 3 {
                break;
            }
            let image = self
                .send(Request::get(challenge.image), true, &response.url)
                .await?;
            challenge
                .fields
                .push(("search_code".into(), captcha::solve(&image.body)?));
            let body = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(challenge.fields)
                .finish();
            let request = Request::post(challenge.action, body.into_bytes())
                .header("Content-Type", "application/x-www-form-urlencoded")
                .header("Origin", BASE);
            response = self.send(request, false, &response.url).await?;
        }
        Err(other(captcha::UNSOLVED))
    }

    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if !accepts(url) {
            return Ok(None);
        }
        let response = self.document(url.as_str()).await?;
        Ok(Some(
            parse::details(&response, &self.settings().sections)?.0,
        ))
    }

    pub async fn related_mangas(&self, manga: &SManga) -> Result<Vec<SManga>, SourceError> {
        let response = self.document(&format!("{BASE}{}", manga.url)).await?;
        parse::related(
            &scraper::Html::parse_document(&response.text()),
            &Url::parse(&response.url).map_err(other)?,
        )
    }
}

#[async_trait]
impl Source for BiliManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let path = self.settings().popular.replace("%d", &page.to_string());
        parse::list(&self.document(&format!("{BASE}{path}")).await?)
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        parse::list(
            &self
                .document(&format!("{BASE}/top/lastupdate/{page}.html"))
                .await?,
        )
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
                mangas: self.manga_by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        let response = if query.is_empty() {
            self.document(&format!("{BASE}{}", settings::path(page, filters)))
                .await?
        } else {
            let mut url = Url::parse(&format!("{BASE}/search")).map_err(other)?;
            url.path_segments_mut()
                .map_err(|()| SourceError::NotFound)?
                .push(&format!("{query}_{page}.html"));
            self.search_document(&url).await?
        };
        if Regex::new(r"/detail/\d+\.html")
            .map_err(other)?
            .is_match(&response.url)
        {
            return Ok(MangasPage {
                mangas: vec![parse::details(&response, &self.settings().sections)?.0],
                has_next_page: false,
            });
        }
        parse::list(&response)
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(settings::filters())
    }
    async fn manga_update(
        &self,
        mut manga: SManga,
        mut chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut related = None;
        let path = manga.url.clone();
        if fetch_details {
            let response = self.document(&format!("{BASE}{path}")).await?;
            let (details, items) = parse::details(&response, &self.settings().sections)?;
            manga = details;
            related = Some(items);
        }
        if fetch_chapters {
            let re = Regex::new(r"/detail/(\d+)\.html").map_err(other)?;
            let id = re
                .captures(&path)
                .ok_or_else(|| other("java.lang.NullPointerException: null"))?;
            chapters = parse::chapters(
                &self
                    .document(&format!("{BASE}/read/{}/catalog", &id[1]))
                    .await?,
            )?;
        }
        Ok(MangaUpdate {
            manga,
            chapters,
            related,
        })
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
        Ok(Url::parse(url).is_ok_and(|url| accepts(&url)))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let url = Url::parse(url).map_err(|_error| SourceError::NotFound)?;
        let manga = self
            .manga_by_url(&url)
            .await?
            .ok_or(SourceError::NotFound)?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.reader(&chapter.url).await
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
        Ok(self
            .send(Request::get(url), true, &format!("{BASE}/"))
            .await?
            .into_fetched())
    }
    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.settings().preferences())
    }
    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        let mut prefs = self.settings();
        match (position, value) {
            (0, PrefValue::Text(path)) => prefs.popular = path,
            (1, PrefValue::Multi(values)) => prefs.sections = values,
            (2, PrefValue::Bool(solve)) => prefs.solve = solve,
            _ => {}
        }
        Ok(prefs.preferences())
    }
}
