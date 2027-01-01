mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::parse::{BASE_URL, TAGS, document_base, parse_details, parse_list, parse_pages};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct MundoHentai {
    info: SourceInfo,
    net: Net,
}

impl MundoHentai {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 141_171_756_957_474_060,
                name: "Mundo Hentai".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Mundo Hentai ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, request: Request) -> Result<(Html, Url, Response), SourceError> {
        let response = self.net.send(request).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = document_base(&doc, &response.url)?;
        Ok((doc, base, response))
    }

    fn page_url(path: String, referer: String) -> Request {
        Request::get(path).header("Referer", referer)
    }

    async fn popular_page(&self, page: i32) -> Result<MangasPage, SourceError> {
        let page_str = if page == 1 {
            String::new()
        } else {
            format!("page/{page}")
        };
        let referer = if page == 1 {
            BASE_URL.to_owned()
        } else {
            format!("{BASE_URL}/category/doujinshi/page/{}", page - 1)
        };
        let (doc, base, _) = self
            .get_document(Self::page_url(
                format!("{BASE_URL}/category/doujinshi/{page_str}"),
                referer,
            ))
            .await?;
        let (mangas, has_next_page) = parse_list(&doc, &base, false)?;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn tag_page(&self, page: i32, slug: &str) -> Result<MangasPage, SourceError> {
        let page_str = if page == 1 {
            String::new()
        } else {
            format!("page/{page}")
        };
        let referer = if page == 1 {
            format!("{BASE_URL}/tags")
        } else {
            format!("{BASE_URL}/tag/{slug}/page/{}", page - 1)
        };
        let (doc, base, _) = self
            .get_document(Self::page_url(
                format!("{BASE_URL}/tag/{slug}/{page_str}"),
                referer,
            ))
            .await?;
        let (mangas, has_next_page) = parse_list(&doc, &base, true)?;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    async fn fetch_to_file(&self, request: Request) -> Result<Fetched, SourceError> {
        Ok(self.net.send(request).await?.success()?.into_fetched())
    }
}

fn tag_state(changes: &[FilterChange]) -> usize {
    changes
        .iter()
        .find(|change| change.position == 1)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn is_web_url(query: &str) -> Option<Url> {
    Url::parse(query)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

#[async_trait]
impl Source for MundoHentai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(parse::filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.popular_page(page).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if is_web_url(query).is_some() {
            return Err(SourceError::Other(
                "getMangaByUrl not implemented".to_owned(),
            ));
        }
        if query.is_empty() {
            let state = tag_state(changes);
            let slug = TAGS
                .get(state)
                .map(|(_, slug)| *slug)
                .ok_or_else(|| SourceError::Other("tag filter index out of range".to_owned()))?;
            if slug.is_empty() {
                return self.popular_page(page).await;
            }
            return self.tag_page(page, slug).await;
        }
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base URL: {error}")))?;
        url.query_pairs_mut().append_pair("s", query);
        let (doc, base, _) = self.get_document(Request::get(url.to_string())).await?;
        let (mangas, has_next_page) = parse_list(&doc, &base, true)?;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, _) = self
            .get_document(Request::get(Self::manga_url(&manga)))
            .await?;
        let (mut details, chapters) = parse_details(&doc, &base, &manga)?;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _, response) = self
            .get_document(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?;
        parse_pages(&doc, &response.url)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let request = Request::get(url).header("Referer", page.url.clone());
        let fetched = self.fetch_to_file(request).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(Request::get(url)).await
    }
}
