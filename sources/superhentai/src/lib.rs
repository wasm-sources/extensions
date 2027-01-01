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

use crate::html::{base_url_of, parse_selector};
use crate::parse::{
    chapter_of, parse_chapter_date, parse_details, parse_manga_list, parse_page_list,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://superhentai.blog";
const HOST: &str = "superhentai.blog";
const NAME: &str = "Super Hentai";
const SOURCE_ID: i64 = 2_703_205_747_448_973_944;
const FILTER_HINT: &str = "Toque em 'Redefinir' para carregar os filtros";

pub struct SuperHentai {
    info: SourceInfo,
    net: Net,
}

impl SuperHentai {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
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
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = base_url_of(&response.url)?;
        Ok((document, base))
    }

    async fn list(&self, path: &str, page: i32) -> Result<MangasPage, SourceError> {
        let url = if page > 1 {
            format!("{BASE_URL}/{path}page/{page}/")
        } else {
            format!("{BASE_URL}/{path}")
        };
        let (document, base) = self.get_doc(&url).await?;
        parse_manga_list(&document, &base)
    }

    async fn search_list(&self, page: i32, query: &str) -> Result<MangasPage, SourceError> {
        let path = if page > 1 {
            format!("{BASE_URL}/page/{page}/")
        } else {
            format!("{BASE_URL}/")
        };
        let mut url = Url::parse(&path)
            .map_err(|error| SourceError::Other(format!("invalid list url: {error}")))?;
        url.query_pairs_mut().append_pair("s", query);
        let (document, base) = self.get_doc(url.as_str()).await?;
        parse_manga_list(&document, &base)
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some(HOST) {
            return Ok(None);
        }
        let (document, base) = self.get_doc(url.as_str()).await?;
        let gallery_selector = parse_selector("#cn-article .description .gallery")?;
        if document.select(&gallery_selector).next().is_none() {
            return Ok(None);
        }
        let mut manga = parse_details(&document, crate::html::strip_domain(base.as_str()))?;
        manga.initialized = true;
        Ok(Some(manga))
    }
}

#[async_trait]
impl Source for SuperHentai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
        }])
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
        self.list("", page).await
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
        self.search_list(page, query).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, _) = self.get_doc(&Self::manga_url(&manga)).await?;
        let date = parse_chapter_date(&document);
        let mut details = parse_details(&document, manga.url.clone())?;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter_of(&manga, date)],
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
        let (document, base) = self.get_doc(&Self::chapter_url(chapter)).await?;
        parse_page_list(&document, &base)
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
            .ok_or_else(|| SourceError::Other("Missing Image URL".to_owned()))?;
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
    fn list_urls_follow_the_page_rule() {
        assert_eq!(
            SuperHentai::manga_url(&SManga {
                url: "/a/".to_owned(),
                ..SManga::default()
            }),
            "https://superhentai.blog/a/"
        );
    }

    #[test]
    fn chapter_urls_are_absolute() {
        assert_eq!(
            SuperHentai::chapter_url(&SChapter {
                url: "/minha-vo-e-muito-puta/".to_owned(),
                ..SChapter::default()
            }),
            "https://superhentai.blog/minha-vo-e-muito-puta/"
        );
    }
}
