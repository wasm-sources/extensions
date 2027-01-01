mod html;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::base_url_of;
use crate::parse::{parse_chapters, parse_details, parse_manga_list, parse_page_list, search_url};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaifc.com";
const NAME: &str = "HentaiFC";
const SOURCE_ID: i64 = 4_541_545_529_482_216_024;

pub struct HentaiFC {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl HentaiFC {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = base_url_of(&response.url)?;
        Ok((document, base))
    }

    async fn list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_doc(url).await?;
        parse_manga_list(&document, &base)
    }

    async fn search_list(&self, query: &str) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_doc(&search_url(query)?).await?;
        let mut page = parse_manga_list(&document, &base)?;
        page.has_next_page = false;
        Ok(page)
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/{}", chapter.url)
    }
}

#[async_trait]
impl Source for HentaiFC {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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
        if page == 1 {
            self.list(&format!("{BASE_URL}/")).await
        } else {
            self.list(&format!("{BASE_URL}/page/{page}")).await
        }
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if page > 1 || query.trim().is_empty() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        self.search_list(query).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, _) = self.get_doc(&Self::manga_url(&manga)).await?;
        let details = parse_details(&document, manga.clone())?;
        let chapters = parse_chapters(&document, &manga.url, (self.now)())?;
        Ok(MangaUpdate {
            manga: SManga {
                initialized: true,
                ..details
            },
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
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let gallery_url = chapter
            .url
            .split_once("/c")
            .map_or_else(|| chapter.url.clone(), |(gallery, _)| gallery.to_owned());
        let (document, _) = self.get_doc(&format!("{BASE_URL}/{gallery_url}")).await?;
        parse_page_list(&document, chapter)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_urls_ask_for_title_matches() {
        assert_eq!(
            search_url("love").unwrap(),
            "https://hentaifc.com/?search=love&search_by=title"
        );
        assert_eq!(
            search_url("a b").unwrap(),
            "https://hentaifc.com/?search=a+b&search_by=title"
        );
    }

    #[test]
    fn gallery_and_chapter_urls_share_the_path() {
        assert_eq!(
            HentaiFC::chapter_url(&SChapter {
                url: "e/91812/c0".to_owned(),
                ..SChapter::default()
            }),
            "https://hentaifc.com/e/91812/c0"
        );
    }
}
