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
use crate::parse::{parse_details, parse_manga_list, parse_page_list};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://bestporncomix.com";
const NAME: &str = "PornComix";
const SOURCE_ID: i64 = 6_627_320_413_337_959_683;

pub struct PornComix {
    info: SourceInfo,
    net: Net,
}

impl PornComix {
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

    async fn list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_doc(&url).await?;
        parse_manga_list(&document, &base)
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    fn search_url(query: &str, page: i32) -> Result<String, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("cannot extend base url".to_owned()))?;
            if page > 1 {
                segments.push("page");
                segments.push(&page.to_string());
            }
        }
        url.query_pairs_mut().append_pair("s", query.trim());
        Ok(url.into())
    }
}

#[async_trait]
impl Source for PornComix {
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
            self.list(format!("{BASE_URL}/allmultking/")).await
        } else {
            self.list(format!("{BASE_URL}/allmultking/page/{page}/"))
                .await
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
        if query.trim().is_empty() {
            return self.popular(page).await;
        }
        self.list(Self::search_url(query, page)?).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated = if fetch_details {
            let (document, base) = self.get_doc(&Self::manga_url(&manga)).await?;
            parse_details(&document, &base, manga)?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            vec![SChapter {
                url: updated.url.clone(),
                name: "CHAPTER".to_owned(),
                ..SChapter::default()
            }]
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: SManga {
                initialized: true,
                ..updated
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
    fn search_urls_match_what_the_site_serves() {
        assert_eq!(
            PornComix::search_url(" love ", 1).unwrap(),
            "https://bestporncomix.com/?s=love"
        );
        assert_eq!(
            PornComix::search_url("love", 2).unwrap(),
            "https://bestporncomix.com/page/2?s=love"
        );
    }
}
