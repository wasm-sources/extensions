mod dto;
mod filters;
#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, nextjs};
use scraper::Html;
use serde::de::DeserializeOwned;
use url::Url;

use crate::dto::{CatalogDto, DetailsDto, ReaderDto, UpdatesDto};
use crate::filters::{apply_filters, build_filters};

pub(crate) const BASE_URL: &str = "https://fl-ares.com";
const SOURCE_ID: i64 = 230_017_529_540_228_175;
const UPDATED_TITLES: i32 = 30;

pub struct AresManga {
    info: SourceInfo,
    net: Net,
}

impl AresManga {
    #[must_use]
    pub fn new(net: Net) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ARESManga".to_owned(),
                lang: "ar".to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: "ARESManga (AR)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json: {error}")))
    }

    async fn get_catalog(
        &self,
        page: i32,
        configure: impl FnOnce(&mut Url),
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/api/catalog"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("chapters_from", "1")
            .append_pair("page", &page.to_string());
        configure(&mut url);
        let catalog: CatalogDto = self.get_json(url.into()).await?;
        Ok(catalog.into_mangas_page())
    }
}

fn manga_web_url(manga_url: &str) -> String {
    let trimmed = manga_url
        .strip_prefix("/series/")
        .unwrap_or(manga_url)
        .strip_suffix('/')
        .unwrap_or_else(|| manga_url.strip_prefix("/series/").unwrap_or(manga_url));
    format!("{BASE_URL}/manga/{trimmed}")
}

fn is_details_payload(value: &serde_json::Value) -> bool {
    value.get("slug").is_some()
        && value.get("chapters").is_some()
        && value.get("genreLabels").is_some()
}

#[async_trait]
impl Source for AresManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_catalog(page, |url| {
            url.query_pairs_mut().append_pair("sort", "votes");
        })
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let offset = page.saturating_sub(1).saturating_mul(UPDATED_TITLES);
        let url = format!("{BASE_URL}/api/home/updates?offset={offset}");
        let updates: UpdatesDto = self.get_json(url).await?;
        Ok(updates.into_mangas_page())
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.get_catalog(page, |url| {
            let trimmed = query.trim();
            if !trimmed.is_empty() {
                url.query_pairs_mut().append_pair("q", trimmed);
            }
            apply_filters(url, filters);
        })
        .await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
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
            .send(Request::get(manga_web_url(&manga.url)))
            .await?
            .success()?;
        let content_type = response
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .map_or("text/html", |(_, value)| value.as_str());
        let details: DetailsDto =
            nextjs::extract(content_type, &response.body, is_details_payload)?;
        let html_str = String::from_utf8_lossy(&response.body);
        let doc = Html::parse_document(&html_str);
        let updated = details.to_smanga(&doc)?;
        let chapters = details.to_schapters()?;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| manga_web_url(&item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/manga/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE_URL}/api/manga/{}", chapter.url);
        let reader: ReaderDto = self.get_json(url).await?;
        reader
            .chapter
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| {
                let index =
                    i32::try_from(index).map_err(|error| SourceError::Other(error.to_string()))?;
                Ok(Page {
                    index,
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                })
            })
            .collect()
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(tx) = progress {
            let _sent = tx.send(100).await;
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

    async fn set_preference(
        &self,
        _index: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}
