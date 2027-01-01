mod filters;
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

use crate::filters::{
    GENRE_POSITION, GENRES, ORDER_POSITION, ORDERS, SORT_POSITION, SORTS, STATUS_POSITION, STATUSES,
};
use crate::parse::{
    doc_base_url, parse_chapters, parse_details, parse_latest, parse_mangas, parse_pages,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://trmanga.com";
const SOURCE_ID: i64 = 7_237_724_101_525_767_746;

pub struct TrManga {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl TrManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "TrManga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("TrManga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn fetch_doc(&self, url: &str) -> Result<(Html, String), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url);
        Ok((doc, base))
    }

    fn search_url(page: i32, query: &str, filters: &[FilterChange]) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/webtoon-listesi"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut params = url.query_pairs_mut();
            params.append_pair("page", &page.to_string());
            let trimmed = query.trim();
            if !trimmed.is_empty() {
                params.append_pair("q", trimmed);
            }
            let genre = filters::value(filters, GENRE_POSITION, GENRES);
            if !genre.is_empty() {
                params.append_pair("genre", genre);
            }
            let status = filters::value(filters, STATUS_POSITION, STATUSES);
            if status == "uptodate" {
                params.append_pair("uptodate", "1");
            } else if !status.is_empty() {
                params.append_pair("status", status);
            }
            let sort = filters::value(filters, SORT_POSITION, SORTS);
            if !sort.is_empty() {
                params.append_pair("sort", sort);
            }
            let short_type = filters::value(filters, ORDER_POSITION, ORDERS);
            if !short_type.is_empty() {
                params.append_pair("short_type", short_type);
            }
        }
        Ok(url.into())
    }

    fn manga_web_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_web_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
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
impl Source for TrManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filters())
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
        let (doc, base) = self
            .fetch_doc(&format!(
                "{BASE_URL}/webtoon-listesi?sort=views&short_type=DESC&page={page}"
            ))
            .await?;
        parse_mangas(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .fetch_doc(&format!("{BASE_URL}/son-eklenenler?page={page}"))
            .await?;
        parse_latest(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = Self::search_url(page, query, filters)?;
        let (doc, base) = self.fetch_doc(&url).await?;
        parse_mangas(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.fetch_doc(&Self::manga_web_url(&manga)).await?;
        let mut details = parse_details(&doc, &base)?;
        details.initialized = true;
        let chapters = parse_chapters(&doc, &base, (self.now)())?;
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
        let manga_url = manga.map(Self::manga_web_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_web_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.fetch_doc(&Self::chapter_web_url(chapter)).await?;
        Ok(parse_pages(&doc, &base)?
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Other("missing page image".to_owned())),
        }
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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

    fn select(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    #[test]
    fn search_urls_follow_the_original_parameter_order() {
        assert_eq!(
            TrManga::search_url(1, "", &[]).unwrap(),
            "https://trmanga.com/webtoon-listesi?page=1&sort=views&short_type=DESC"
        );
        assert_eq!(
            TrManga::search_url(2, " love ", &[select(0, 2)]).unwrap(),
            "https://trmanga.com/webtoon-listesi?page=2&q=love&sort=updated&short_type=DESC"
        );
        assert_eq!(
            TrManga::search_url(1, "", &[select(2, 3)]).unwrap(),
            "https://trmanga.com/webtoon-listesi?page=1&uptodate=1&sort=views&short_type=DESC"
        );
        assert_eq!(
            TrManga::search_url(1, "", &[select(2, 1), select(3, 5)]).unwrap(),
            "https://trmanga.com/webtoon-listesi?page=1&genre=dogaustu&status=continues&sort=views&short_type=DESC"
        );
    }
}
