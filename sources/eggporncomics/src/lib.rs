#[cfg(target_arch = "wasm32")]
mod wasm;

mod filters;
mod html;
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

use crate::filters::{CATEGORIES, COMICS, category_part, comics_part};
use crate::html::doc_base_url;
use crate::parse::{parse_manga_list, parse_manga_update, parse_pages};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://eggporncomics.com";
const SOURCE_ID: i64 = 7_229_505_035_165_953_281;
const SOURCE_NAME: &str = "Eggporncomics";

pub struct Eggporncomics {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl Eggporncomics {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    async fn list_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(url).await?;
        parse_manga_list(&document, &base)
    }
}

#[async_trait]
impl Source for Eggporncomics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Leave query blank to use filters".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            select("Category", CATEGORIES),
            select("Comics", COMICS),
        ])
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
        self.list_page(format!("{BASE_URL}/category/1/anime-comics?page={page}"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list_page(format!("{BASE_URL}/latest-comics?page={page}"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut category = 0;
        let mut comics = 0;
        for change in filters {
            match change.position {
                2 => {
                    if let Some(state) = change.select_state.and_then(|s| usize::try_from(s).ok()) {
                        category = state;
                    }
                }
                3 => {
                    if let Some(state) = change.select_state.and_then(|s| usize::try_from(s).ok()) {
                        comics = state;
                    }
                }
                _ => {}
            }
        }
        let url = if query.trim().is_empty() {
            filter_url(category, comics, page)?
        } else {
            search_url(query, page)?
        };
        let response = self.net.send(Request::get(url)).await?;
        if !(200..300).contains(&response.code) {
            if response.url.contains("category-tag") && response.code == 404 {
                return Ok(MangasPage {
                    mangas: Vec::new(),
                    has_next_page: false,
                });
            }
            return Err(SourceError::Http {
                code: response.code,
            });
        }
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        parse_manga_list(&document, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::manga_url(&manga)))
            .await?
            .success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        let (details, chapter) =
            parse_manga_update(&document, &base, &response.url, manga, (self.now)())?;
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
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
        let (document, base) = self.get_document(Self::chapter_url(chapter)).await?;
        parse_pages(&document, &base)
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
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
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

fn select(name: &str, values: &[(&str, Option<&str>)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: values
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn search_url(query: &str, page: i32) -> Result<String, SourceError> {
    let slug: String = query
        .chars()
        .map(|character| {
            if character.is_whitespace() || character == '\'' {
                '-'
            } else {
                character
            }
        })
        .collect();
    let mut url = Url::parse(&format!("{BASE_URL}/search/{slug}"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    url.query_pairs_mut().append_pair("page", &page.to_string());
    Ok(url.into())
}

fn filter_url(category: usize, comics: usize, page: i32) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    let category = category_part(category);
    let comics = comics_part(comics);
    let path = match (category, comics) {
        (Some(category), Some(comics)) => format!("category-tag/{category}/{comics}"),
        (Some(category), None) => format!("category/{category}"),
        (None, Some(comics)) => format!("comics-tag/{comics}"),
        (None, None) => String::new(),
    };
    if !path.is_empty() {
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot build url".to_owned()))?
            .extend(path.split('/'));
    }
    url.query_pairs_mut().append_pair("page", &page.to_string());
    Ok(url.into())
}
