mod date;
mod parse;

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

use crate::parse::{parse_chapters, parse_pages};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.egscomics.com";
const ARCHIVE_URL: &str = "/comic/archive";
const NEWS_URL: &str = "/egsnp/archive";
const SKETCHBOOK_URL: &str = "/sketchbook/archive";
const AUTHOR: &str = "Dan Shive";
const THUMBNAIL_URL: &str = "https://static.tumblr.com/8cee5e83d26a8a96ad5e51b67f2e340e/j8ipbno/fXFoj0zh9/tumblr_static_1f2fhwjyya74gsgs888g8k880.png";
const CORE_DESCRIPTION: &str = "El Goonish Shive is a comic about a group of teenagers who face both real life and bizarre, supernatural situations. \n\nIt is a comedy mixed with drama and is recommended for audiences thirteen and older.";
const NEWS_DESCRIPTION: &str = "El Goonish Shive is a comic about a group of teenagers who face both real life and bizarre, supernatural situations. \n\nIt is a comedy mixed with drama and is recommended for audiences thirteen and older. \n\nEGS:NP is a subsection with short stories that generally aren't canon unless stated";
const SKETCHBOOK_DESCRIPTION: &str = "El Goonish Shive is a comic about a group of teenagers who face both real life and bizarre, supernatural situations. \n\nIt is a comedy mixed with drama and is recommended for audiences thirteen and older. \n\nThe Sketchbook section is full of one-shot gags, sketches, comics that don't fit elsewhere.";

pub struct ElGoonishShive {
    info: SourceInfo,
    net: Net,
}

impl ElGoonishShive {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 6_631_281_276_194_159_210,
                name: "El Goonish Shive".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("El Goonish Shive ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga(title: String, url: &str, description: &str) -> SManga {
        SManga {
            url: url.to_owned(),
            title: Some(title),
            artist: Some(AUTHOR.to_owned()),
            author: Some(AUTHOR.to_owned()),
            status: 1,
            description: Some(description.to_owned()),
            thumbnail_url: Some(THUMBNAIL_URL.to_owned()),
            initialized: true,
            ..SManga::default()
        }
    }

    fn popular_mangas(&self) -> Vec<SManga> {
        let name = self.info.name.clone();
        vec![
            Self::manga(name.clone(), ARCHIVE_URL, CORE_DESCRIPTION),
            Self::manga(format!("{name}: NewsPaper"), NEWS_URL, NEWS_DESCRIPTION),
            Self::manga(
                format!("{name} Sketchbook"),
                SKETCHBOOK_URL,
                SKETCHBOOK_DESCRIPTION,
            ),
        ]
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response: Response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((document, base))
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
impl Source for ElGoonishShive {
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: self.popular_mangas(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        _query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        Ok(MangasPage::default())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let (document, _) = self.get_document(Self::manga_url(&manga)).await?;
        Ok(MangaUpdate {
            manga,
            chapters: parse_chapters(&document)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self.get_document(Self::chapter_url(chapter)).await?;
        parse_pages(&document, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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

#[cfg(target_arch = "wasm32")]
mod wasm;
