#[cfg(target_arch = "wasm32")]
mod wasm;

mod parse;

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

use crate::parse::{
    chapter_id, has_next_page, parse_chapters, parse_listing, parse_manga_details, parse_page_list,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangakuro.net";
const SOURCE_ID: i64 = 4_278_045_440_527_026_000;

pub struct MangaKuro {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl MangaKuro {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaKuro".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MangaKuro ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    fn list_url(path: &str, page: i32, param: &str, value: &str) -> Result<String, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url {BASE_URL}: {error}")))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot hold path segments".to_owned()))?
            .extend([path, &page.to_string()]);
        url.query_pairs_mut().append_pair(param, value);
        Ok(url.into())
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, String), SourceError> {
        let response = self.net.send(Request::get(url.clone())).await?.success()?;
        Ok((Html::parse_document(&response.text()), url))
    }

    async fn list(
        &self,
        path: &str,
        page: i32,
        param: &str,
        value: &str,
    ) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(Self::list_url(path, page, param, value)?)
            .await?;
        Ok(MangasPage {
            mangas: parse_listing(&doc, &base)?,
            has_next_page: has_next_page(&doc)?,
        })
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for MangaKuro {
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
        self.list("all-manga", page, "sort", "views").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list("all-manga", page, "sort", "latest-updated").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.list("search", page, "keyword", query).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(Self::manga_url(&manga)).await?;
        parse_manga_details(&doc, &base, &mut manga)?;
        let chapters = parse_chapters(&doc, &base, (self.now)())?;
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = Self::chapter_url(chapter);
        let id = {
            let (doc, _) = self.get_doc(chapter_url.clone()).await?;
            chapter_id(&doc)?
        };
        let Some(id) = id else {
            return Ok(Vec::new());
        };
        let request = Request::get(format!("{BASE_URL}/ajax/image/list/chap/{id}"))
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Referer", &chapter_url);
        let response = self.net.send(request).await?.success()?;
        parse_page_list(&response.text(), &chapter_url)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_urls_carry_the_sort_parameter() {
        assert_eq!(
            MangaKuro::list_url("all-manga", 2, "sort", "views").unwrap(),
            "https://mangakuro.net/all-manga/2?sort=views"
        );
        assert_eq!(
            MangaKuro::list_url("all-manga", 1, "sort", "latest-updated").unwrap(),
            "https://mangakuro.net/all-manga/1?sort=latest-updated"
        );
        assert_eq!(
            MangaKuro::list_url("search", 1, "keyword", "love").unwrap(),
            "https://mangakuro.net/search/1?keyword=love"
        );
    }

    #[test]
    fn source_urls_prefix_the_base_url() {
        let chapter = SChapter {
            url: "/manga/some-slug/di1hua".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            MangaKuro::chapter_url(&chapter),
            "https://mangakuro.net/manga/some-slug/di1hua"
        );
    }
}
