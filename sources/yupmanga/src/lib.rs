mod fetch;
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
use fetch::{Fetch, xhr};
use std::sync::Arc;
use tokio::sync::Mutex;
use url::Url;

const NAME: &str = "Yupmanga";
const BASE: &str = "https://www.yupmanga.com";
const ROOT: &str = "https://www.yupmanga.com/";

pub struct Yupmanga {
    info: SourceInfo,
    net: Net,
    webview: Arc<dyn WebView>,
    rate: RateLimit,
    challenge: Mutex<()>,
}

fn series(id: &str) -> String {
    format!("{BASE}/series.php?id={id}")
}

fn param(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

fn link(url: &Url) -> Option<String> {
    if !matches!(url.scheme(), "https" | "http")
        || url.host_str()? != "www.yupmanga.com"
        || url.path() != "/series.php"
    {
        return None;
    }
    param(url, "id").filter(|v| !v.is_empty())
}

fn chapter_url(url: &str) -> String {
    if url.starts_with("/ajax/") {
        return series(
            &Url::parse(&format!("{BASE}{url}"))
                .ok()
                .and_then(|u| param(&u, "s"))
                .unwrap_or_default(),
        );
    }
    series(url.split_once('#').map_or(url, |(_, id)| id))
}

fn encode(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

fn json<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, SourceError> {
    serde_json::from_slice(body).map_err(|e| SourceError::Other(e.to_string()))
}

impl Yupmanga {
    #[must_use]
    pub fn new(net: Net, webview: Arc<dyn WebView>) -> Self {
        Self {
            info: SourceInfo {
                id: 4_437_245_120_973_625_796,
                name: NAME.into(),
                lang: "es".into(),
                display_name: format!("{NAME} (ES)"),
                supports_latest: true,
                is_configurable: false,
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
            net,
            webview,
            rate: RateLimit::default(),
            challenge: Mutex::new(()),
        }
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        if matches!(self.net, Net::Host(_)) {
            self.rate.wait(1, 1);
        }
        self.net.send(request).await
    }

    async fn document(&self, url: &str, referer: &str) -> Result<Response, SourceError> {
        self.send(Fetch::Document.request(url, referer)?)
            .await?
            .success()
    }

    async fn details(&self, manga: SManga) -> Result<SManga, SourceError> {
        let response = self.document(&series(&manga.url), ROOT).await?;
        parse::details(manga, &response.text())
    }

    async fn chapters(&self, id: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let id_param = encode(id);
        for page in 1..=i32::MAX {
            let url = format!(
                "{BASE}/ajax/load_chapters.php?series_id={id_param}&page={page}&order=newest_first"
            );
            let response = self.send(xhr(Request::get(url), ROOT)).await?.success()?;
            let data: parse::ChapterList = json(&response.body)?;
            chapters.extend(parse::chapters(&data.html, id)?);
            if data.current_page.unwrap_or(1) >= data.total_pages.unwrap_or(1) {
                break;
            }
        }
        Ok(chapters)
    }
}
#[async_trait]
impl Source for Yupmanga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _: i32) -> Result<MangasPage, SourceError> {
        parse::list(&self.document(&format!("{BASE}/top"), ROOT).await?, false)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        parse::list(
            &self.document(&format!("{ROOT}?page={page}"), ROOT).await?,
            false,
        )
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query = query.trim();
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = if let Some(id) = link(&url) {
                vec![
                    self.details(SManga {
                        url: id,
                        ..SManga::default()
                    })
                    .await?,
                ]
            } else {
                vec![]
            };
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        if query.encode_utf16().count() < 3 {
            return Err(SourceError::Other(
                "El término de búsqueda debe tener al menos 3 caracteres.".into(),
            ));
        }
        parse::list(
            &self
                .document(
                    &format!("{BASE}/search.php?q={}&page={page}", encode(query)),
                    ROOT,
                )
                .await?,
            true,
        )
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![])
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga = if fetch_details {
            self.details(manga).await?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.chapters(&manga.url).await?
        } else {
            chapters
        };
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
        Ok((
            manga.map(|m| series(&m.url)),
            chapters.iter().map(|c| Some(chapter_url(&c.url))).collect(),
        ))
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(Url::parse(url).is_ok_and(|u| link(&u).is_some()))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let id = Url::parse(url)
            .ok()
            .and_then(|u| link(&u))
            .ok_or(SourceError::NotFound)?;
        Ok(ResolvedResource::Manga {
            manga: self
                .details(SManga {
                    url: id,
                    ..SManga::default()
                })
                .await?,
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
            .send(Fetch::Image.request(url, ROOT)?)
            .await?
            .success()?
            .into_fetched())
    }

    async fn set_preference(&self, _: usize, _: PrefValue) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}
