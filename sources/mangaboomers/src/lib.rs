mod dto;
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
use tokio::sync::mpsc::Sender;

use crate::dto::{ChapterGroupDto, MangaDto, MangaInfoDto, PagesDto, SearchDto};
use crate::parse::{
    BASE_URL, FILTER_HINT, api_url, chapter_data_url, chapter_url, encode_query, manga_url,
    page_data_url, resolve_url,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 6_514_091_602_606_681_124;

pub struct MangaBoomers {
    info: SourceInfo,
    net: Net,
}

impl MangaBoomers {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Manga Boomers".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Manga Boomers ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn post_json(&self, endpoint: &str, body: &str) -> Result<Vec<u8>, SourceError> {
        let request = Request::post(api_url(endpoint), body.as_bytes().to_vec())
            .header("Content-Type", "application/json")
            .header("Referer", format!("{BASE_URL}/read"));
        Ok(self.net.send(request).await?.body)
    }

    async fn get_json(&self, url: &str) -> Result<Vec<u8>, SourceError> {
        Ok(self.net.send(Request::get(url)).await?.body)
    }

    async fn fetch_list(&self, endpoint: &str) -> Result<MangasPage, SourceError> {
        let body = self.post_json(endpoint, "{}").await?;
        let mangas: Vec<MangaDto> =
            serde_json::from_slice(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: mangas.iter().map(MangaDto::to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn get_details(&self, id: i64) -> Result<SManga, SourceError> {
        let body = format!("{{\"mangaId\":{id}}}");
        let response = self.post_json("mangaInfo", &body).await?;
        let info: MangaInfoDto = serde_json::from_slice(&response)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(info.to_smanga())
    }

    async fn get_chapters(&self, manga_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let body = self.get_json(&chapter_data_url(manga_id)).await?;
        let groups: Vec<ChapterGroupDto> =
            serde_json::from_slice(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        let mut chapters: Vec<SChapter> = groups
            .iter()
            .flat_map(|group| group.chapters.iter())
            .map(|chapter| chapter.to_schapter(manga_id))
            .collect();
        chapters.reverse();
        Ok(chapters)
    }

    fn manga_id_of(chapter: &SChapter) -> Result<&str, SourceError> {
        chapter
            .memo
            .get(dto::MANGA_ID)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))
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
impl Source for MangaBoomers {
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list("popularmangalist").await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list("newmangalist").await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let search = query.trim();
        let response = self.post_json("searchManga", "{\"genres\":[]}").await?;
        let found: SearchDto = serde_json::from_slice(&response)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mangas = found
            .mangas
            .iter()
            .filter(|manga| {
                search.is_empty() || manga.name.to_lowercase().contains(&search.to_lowercase())
            })
            .map(MangaDto::to_smanga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut updated = if fetch_details {
            let id = manga.url.parse::<i64>().map_err(|error| {
                SourceError::Other(format!("java.lang.NumberFormatException: {error}"))
            })?;
            self.get_details(id).await?
        } else {
            manga.clone()
        };
        updated.initialized = true;
        let chapters = if fetch_chapters {
            self.get_chapters(&manga.url).await?
        } else {
            chapters
        };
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
        let manga_url = manga.map(|manga| manga_url(&manga.url));
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            let manga_id = Self::manga_id_of(chapter)?;
            chapter_urls.push(Some(chapter_url(chapter, manga_id)));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let manga_id = Self::manga_id_of(chapter)?;
        let body = self
            .get_json(&page_data_url(manga_id, &encode_query(&chapter.url)))
            .await?;
        let pages: PagesDto =
            serde_json::from_slice(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(pages
            .pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: resolve_url(BASE_URL, &page.image),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))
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
