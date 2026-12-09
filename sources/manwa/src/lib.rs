mod filters;
mod markdown;
mod parse;
mod prefs;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Display;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use cbc::cipher::{BlockDecryptMut, KeyIvInit, block_padding::NoPadding};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::Html;
use tokio::sync::{Mutex as AsyncMutex, mpsc::Sender};
use url::Url;

use crate::parse::{document_base, select, text};
use crate::prefs::{BASE, Prefs};

type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
type TagList = Vec<(String, String)>;

pub struct Manwa {
    info: SourceInfo,
    net: Net,
    now: Clock,
    prefs: Mutex<Prefs>,
    tags: AsyncMutex<TagCache>,
}

#[derive(Default)]
struct TagCache {
    data: Option<TagList>,
    fetched_at: i64,
    attempts: u8,
}

#[derive(Clone, Copy)]
enum Fetch {
    Document,
    Xhr,
    Image,
}

impl Fetch {
    fn request(self, url: String, base: &str) -> Request {
        let (accept, mode, dest) = match self {
            Self::Document => (
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
                "navigate",
                "document",
            ),
            Self::Xhr => ("*/*", "cors", "empty"),
            Self::Image => (
                "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8",
                "no-cors",
                "image",
            ),
        };
        let secure = url.starts_with("https://");
        let same_origin = Url::parse(&url)
            .ok()
            .zip(Url::parse(base).ok())
            .is_some_and(|(url, site)| url.origin() == site.origin());
        let request = Request::get(url)
            .header("Accept", accept)
            .header("Referer", format!("{base}/"))
            .header("Cache-Control", "max-age=600");
        if secure {
            let request = request
                .header("Sec-Fetch-Mode", mode)
                .header("Sec-Fetch-Dest", dest);
            if same_origin {
                request.header("Sec-Fetch-Site", "same-origin")
            } else {
                request
            }
        } else {
            request
        }
    }
}

impl Manwa {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 1_795_888_684_783_606_321,
                name: "漫蛙".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("漫蛙 ({})", lang.to_uppercase()),
                base_url: Some(BASE.to_owned()),
                home_url: Some(BASE.to_owned()),
            },
            net,
            now,
            prefs: Mutex::new(Prefs::default()),
            tags: AsyncMutex::new(TagCache::default()),
        }
    }

    fn prefs(&self) -> Result<MutexGuard<'_, Prefs>, SourceError> {
        self.prefs.lock().map_err(other)
    }

    async fn get(&self, base: &str, url: String, fetch: Fetch) -> Result<Response, SourceError> {
        let use_mirror = url.starts_with(base);
        let request = fetch.request(url, base);
        let headers = request.headers.clone();
        let response = self.net.send(request).await.and_then(decrypt_image);
        let failed = match &response {
            Ok(response) => !(200..300).contains(&response.code),
            Err(error) => !error.to_string().contains("Cloudflare"),
        };
        if use_mirror && failed && self.update_mirror(headers, base).await {
            return Err(other(
                "镜像网址已自动更新，请在插件设置中选择合适的镜像网址并重启应用（如果反复提示，可能是服务器故障）",
            ));
        }
        response
    }

    async fn update_mirror(&self, headers: Vec<(String, String)>, base: &str) -> bool {
        let redirect = {
            let Ok(prefs) = self.prefs() else {
                return false;
            };
            if prefs.updated_mirrors.is_some() {
                return true;
            }
            prefs.redirect().to_owned()
        };
        let mut request = Request::get(redirect);
        request.headers = headers;
        let Ok(response) = self.net.send(request).await.and_then(Response::success) else {
            return false;
        };
        let Some(mirrors) = extract_mirrors(&response.text()) else {
            return false;
        };
        if let Ok(mut prefs) = self.prefs()
            && prefs.base() == base
        {
            prefs.updated_mirrors = Some(mirrors);
        }
        true
    }

    async fn document(&self, base: &str, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.get(base, url, Fetch::Document).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = document_base(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn current_tags(&self, base: &str, before_refresh: bool) -> Option<TagList> {
        let mut cache = self.tags.lock().await;
        let previous = cache.data.clone();
        let now = (self.now)();
        let fresh = previous.is_some() && now.saturating_sub(cache.fetched_at) <= 259_200_000;
        if !fresh && cache.attempts < 3 {
            cache.attempts += 1;
            if let Ok((doc, _)) = self.document(base, format!("{base}/booklist")).await
                && let Ok(tags) = filters::tags(&doc)
            {
                cache.data = Some(tags);
                cache.fetched_at = now;
                cache.attempts = 0;
            }
        }
        if before_refresh {
            previous
        } else {
            cache.data.clone()
        }
    }

    async fn fetch(&self, url: &str) -> Result<Fetched, SourceError> {
        let base = self.prefs()?.base().to_owned();
        Ok(self
            .get(&base, url.to_owned(), Fetch::Image)
            .await?
            .success()?
            .into_fetched())
    }
}

fn other(error: impl Display) -> SourceError {
    SourceError::Other(error.to_string())
}

fn extract_mirrors(body: &str) -> Option<Vec<String>> {
    let doc = Html::parse_document(body);
    let script = select("script").ok()?;
    let regex = Regex::new(r#"atob\(['"]([A-Za-z0-9+/=]+)['"]\)"#).ok()?;
    for element in doc.select(&script) {
        for line in element.text().collect::<String>().lines().map(str::trim) {
            if line.starts_with("var lks = JSON.parse(atob(")
                && let Some(captures) = regex.captures(line)
            {
                let bytes = STANDARD.decode(captures.get(1)?.as_str()).ok()?;
                let mirrors: Vec<String> = serde_json::from_slice(&bytes).ok()?;
                return Some(
                    mirrors
                        .into_iter()
                        .map(|url| url.trim_end_matches('/').to_owned())
                        .collect(),
                );
            }
        }
    }
    None
}

fn decrypt_image(mut response: Response) -> Result<Response, SourceError> {
    if response.url.ends_with("?v=20220724") {
        let key = b"my2ecret782ecret";
        cbc::Decryptor::<aes::Aes128>::new(key.into(), key.into())
            .decrypt_padded_mut::<NoPadding>(&mut response.body)
            .map_err(other)?;
        response
            .headers
            .retain(|(key, _)| !key.eq_ignore_ascii_case("content-type"));
        response
            .headers
            .push(("Content-Type".to_owned(), "image/webp".to_owned()));
    }
    Ok(response)
}

#[async_trait]
impl Source for Manwa {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let base = self.prefs()?.base().to_owned();
        Ok(filters::filters(
            self.current_tags(&base, true).await.as_deref(),
        ))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.prefs()?.screen())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        let mut prefs = self.prefs()?;
        prefs.set(position, value);
        Ok(prefs.screen())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let base = self.prefs()?.base().to_owned();
        let (doc, base) = self.document(&base, format!("{base}/rank")).await?;
        Ok(MangasPage {
            mangas: parse::popular(&doc, &base)?,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (base, image_host) = {
            let prefs = self.prefs()?;
            (prefs.base().to_owned(), prefs.image_host.clone())
        };
        let offset = page.wrapping_mul(15).wrapping_sub(15);
        let response = self
            .get(
                &base,
                format!("{base}/getUpdate?page={offset}&date="),
                Fetch::Xhr,
            )
            .await?
            .success()?;
        let latest: parse::Latest = serde_json::from_slice(&response.body).map_err(other)?;
        let (doc, _) = self
            .document(&base, format!("{base}/update{image_host}"))
            .await?;
        let host = doc
            .select(&select(".manga-list-2-cover-img")?)
            .next()
            .and_then(|img| img.attr(":src"))
            .map_or_default(|src| {
                src.chars()
                    .skip(1)
                    .take_while(|ch| *ch != '\'')
                    .collect::<String>()
            });
        Ok(MangasPage {
            mangas: latest
                .books
                .into_iter()
                .map(|book| book.manga(&host))
                .collect(),
            has_next_page: latest.total > offset.wrapping_add(15),
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if Url::parse(query).is_ok_and(|url| matches!(url.scheme(), "http" | "https")) {
            return Err(other("java.lang.Exception: getMangaByUrl not implemented"));
        }
        let base = self.prefs()?.base().to_owned();
        let book_list = query.is_empty() || query.contains('-');
        let tags = if book_list {
            self.current_tags(&base, false).await
        } else {
            None
        };
        let url = filters::search_url(&base, page, query, changes, tags.as_deref())?;
        let (doc, base) = self.document(&base, url.into()).await?;
        let (mangas, has_next_page) = parse::search(&doc, &base, book_list)?;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(other(
                "java.lang.IllegalStateException: getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)",
            ));
        }
        let base = self.prefs()?.base().to_owned();
        let (doc, base) = self.document(&base, format!("{base}{}", manga.url)).await?;
        parse::update(&doc, &base, manga)
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let prefs = self.prefs()?;
        let base = prefs.base();
        Ok((
            manga.map(|manga| format!("{base}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{base}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (base, image_host) = {
            let prefs = self.prefs()?;
            (prefs.base().to_owned(), prefs.image_host.clone())
        };
        self.get(&base, format!("{base}/static/images/pv.gif"), Fetch::Image)
            .await?;
        let (doc, base) = self
            .document(&base, format!("{base}{}{image_host}", chapter.url))
            .await?;
        let hosts: Vec<_> = doc
            .select(&select(".img-hosts > a")?)
            .map(|host| (text(host), host.attr("href").unwrap_or_default().to_owned()))
            .collect();
        if !hosts.is_empty() {
            self.prefs()?.image_hosts = hosts;
        }
        parse::pages(&doc, &base)
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let image = page
            .image_url
            .as_deref()
            .filter(|url| !url.is_empty())
            .ok_or(SourceError::Unsupported)?;
        let fetched = self.fetch(image).await?;
        if let Some(progress) = progress {
            let _ = progress.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch(url).await
    }
}
