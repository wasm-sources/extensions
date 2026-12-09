mod dto;
mod filters;
mod nextjs;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterList, ChapterPages, MangaDetails, MangaList};
use crate::nextjs::NextJsDoc;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://lmtos.net";
const SOURCE_ID: i64 = 7_732_736_838_916_328_250;

pub struct Lmtos {
    info: SourceInfo,
    net: Net,
}

impl Lmtos {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Lmtos".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Lmtos ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/manga/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/manga/{}", chapter.url)
    }

    async fn fetch_doc(&self, url: String) -> Result<NextJsDoc, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(NextJsDoc::parse(&response.text()))
    }

    async fn fetch_series(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
        default_sort: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/series"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        filters::apply_query_params(&mut url, page, query, filters, default_sort);
        let doc = self.fetch_doc(url.to_string()).await?;
        let Some(result) = doc.extract::<MangaList>(&|map| {
            map.contains_key("mangas") && map.contains_key("total") && map.contains_key("pageSize")
        }) else {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        };
        let has_next_page = page.saturating_mul(result.page_size) < result.total;
        Ok(MangasPage {
            mangas: result
                .mangas
                .into_iter()
                .map(dto::MangaDto::into_smanga)
                .collect(),
            has_next_page,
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
impl Source for Lmtos {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::build_filters())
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
        self.fetch_series(page, "", &[], "rating").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_series(page, "", &[], "recent").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.fetch_series(page, query, filters, "title").await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let doc = self.fetch_doc(Self::manga_url(&manga)).await?;
        let details = doc
            .extract::<MangaDetails>(&|map| {
                map.get("manga")
                    .and_then(Value::as_object)
                    .is_some_and(|m| m.contains_key("slug") && m.contains_key("title"))
            })
            .ok_or_else(|| SourceError::Other("missing manga details".to_owned()))?
            .manga
            .into_smanga();
        let chapters = doc
            .extract::<ChapterList>(&|map| {
                map.contains_key("chapters") && map.contains_key("manga")
            })
            .map_or_default(|result| {
                let slug = result.manga.slug;
                result
                    .chapters
                    .into_iter()
                    .map(|chapter| chapter.into_schapter(&slug))
                    .collect()
            });
        Ok(MangaUpdate {
            manga: details,
            chapters,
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
        let doc = self.fetch_doc(Self::chapter_url(chapter)).await?;
        let Some(result) = doc.extract::<ChapterPages>(&|map| {
            map.get("chapter")
                .and_then(Value::as_object)
                .is_some_and(|c| {
                    c.contains_key("slug")
                        && c.contains_key("number")
                        && c.contains_key("createdAt")
                })
        }) else {
            return Ok(Vec::new());
        };
        Ok(result
            .chapter
            .pages
            .unwrap_or_default()
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
            })
            .collect())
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
            let _ = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}
