mod dto;
mod filters;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    CatalogDto, ChapterListDto, DetailsDto, FilterData, MANGA_ID, PagesDto, RelatedDto, TagsDto,
    TeamsDto,
};
use crate::filters::{apply_filters, build_filters};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 7_007_780_003_396_282_300;
const BASE_URL: &str = "https://mangalove.ru";
const API_URL: &str = "https://mangalove.ru/api/v1";
const API_KEY: &str = "a5e6bd2ad6b0b838a4d332757981f03a5639c937c4d92a9af9ddf7e330da94ad";
const CHAPTERS_PER_PAGE: i32 = 100;

pub struct MangaLove {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    filter_data: Mutex<Option<FilterData>>,
}

impl MangaLove {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaLove".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MangaLove ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            filter_data: Mutex::new(None),
        }
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let request = Request::get(url).header("X-API-Key", API_KEY);
        let response = self.net.send(request).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn base_url() -> Result<Url, SourceError> {
        Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))
    }

    fn catalog_url(page: i32) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/manga/catalog"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("lang", "ru")
            .append_pair("translation", "ru")
            .append_pair("licensed", "exclude")
            .append_pair("per_page", "30")
            .append_pair("page", &page.to_string());
        Ok(url)
    }

    async fn fetch_catalog(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let base = Self::base_url()?;
        let catalog: CatalogDto = self.get_json(url.as_str()).await?;
        Ok(MangasPage {
            mangas: catalog
                .manga
                .into_iter()
                .map(|item| item.into_smanga(&base))
                .collect(),
            has_next_page: catalog.has_more,
        })
    }

    async fn get_details(&self, id: &str) -> Result<SManga, SourceError> {
        let base = Self::base_url()?;
        let details: DetailsDto = self
            .get_json(&format!("{API_URL}/manga/{id}?lang=ru"))
            .await?;
        let tags: TagsDto = self
            .get_json(&format!("{API_URL}/title-tags/manga/{id}"))
            .await?;
        Ok(details.into_smanga(&base, tags.tags))
    }

    async fn get_chapter_page(
        &self,
        manga_id: &str,
        page: i32,
        branch: Option<i32>,
    ) -> Result<ChapterListDto, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/manga/{manga_id}/chapters"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("lang", "ru");
            pairs.append_pair("page", &page.to_string());
            if let Some(branch_id) = branch {
                pairs.append_pair("branch", &branch_id.to_string());
            }
        }
        self.get_json(url.as_str()).await
    }

    async fn get_chapters(&self, manga_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let first_page = self.get_chapter_page(manga_id, 1, None).await?;
        if first_page.language.as_deref() != Some("ru") {
            return Ok(Vec::new());
        }
        let total_pages = page_count(first_page.total);
        let alt_branches: Vec<(i32, i32)> = first_page
            .branches
            .iter()
            .filter(|branch| branch.is_alt)
            .map(|branch| (branch.id, page_count(branch.chapters)))
            .collect();

        let mut raw_chapters = first_page.chapters;
        for page in 2..=total_pages {
            let next = self.get_chapter_page(manga_id, page, None).await?;
            raw_chapters.extend(next.chapters);
        }
        for (branch_id, pages) in alt_branches {
            for page in 1..=pages {
                let next = self
                    .get_chapter_page(manga_id, page, Some(branch_id))
                    .await?;
                raw_chapters.extend(next.chapters);
            }
        }

        let mut numbered = Vec::with_capacity(raw_chapters.len());
        for chapter in raw_chapters {
            let num = chapter.number()?;
            numbered.push((num, chapter));
        }
        numbered.sort_by(|(a, _), (b, _)| b.total_cmp(a));
        numbered
            .into_iter()
            .map(|(_, chapter)| chapter.into_schapter(manga_id))
            .collect()
    }

    fn cached_filter_data(&self) -> Option<FilterData> {
        self.filter_data.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_filter_data(&self) -> Result<FilterData, SourceError> {
        if let Some(cached) = self.cached_filter_data() {
            return Ok(cached);
        }
        let tags: TagsDto = self.get_json(&format!("{API_URL}/title-tags")).await?;
        let teams: TeamsDto = self
            .get_json(&format!("{API_URL}/translators/teams"))
            .await?;
        let data = FilterData {
            tags: tags
                .tags
                .into_iter()
                .filter(|tag| tag.titles != Some(0))
                .collect(),
            teams: teams
                .teams
                .into_iter()
                .filter(|team| team.titles != 0)
                .collect(),
        };
        if let Ok(mut guard) = self.filter_data.lock() {
            *guard = Some(data.clone());
        }
        Ok(data)
    }

    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Self::base_url()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        if segments.first().copied() != Some("manga") {
            return Ok(None);
        }
        let Some(id) = segments
            .get(1)
            .copied()
            .filter(|segment| !segment.is_empty())
        else {
            return Ok(None);
        };
        Ok(Some(self.get_details(id).await?))
    }

    pub async fn related_mangas(&self, manga: &SManga) -> Result<Vec<SManga>, SourceError> {
        let base = Self::base_url()?;
        let related: RelatedDto = self
            .get_json(&format!(
                "{API_URL}/manga/{}/similar?limit=12&lang=ru",
                manga.url
            ))
            .await?;
        Ok(related
            .similar
            .into_iter()
            .map(|item| item.into_smanga(&base))
            .collect())
    }
}

fn page_count(chapters: i32) -> i32 {
    if chapters <= 0 {
        return 0;
    }
    (chapters + CHAPTERS_PER_PAGE - 1) / CHAPTERS_PER_PAGE
}

#[async_trait]
impl Source for MangaLove {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = Self::catalog_url(page)?;
        url.query_pairs_mut().append_pair("sort", "followedCount");
        self.fetch_catalog(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = Self::catalog_url(page)?;
        url.query_pairs_mut().append_pair("sort", "siteLatest");
        self.fetch_catalog(&url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Self::catalog_url(page)?;
        if !query.trim().is_empty() {
            url.query_pairs_mut().append_pair("q", query);
        }
        let data = self.cached_filter_data();
        apply_filters(&mut url, filters, data.as_ref());
        self.fetch_catalog(&url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(data) = self.cached_filter_data() {
            return Ok(build_filters(Some(&data)));
        }
        let filters = build_filters(None);
        let _preload = self.load_filter_data().await;
        Ok(filters)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_id = manga.url.clone();
        let updated_manga = if fetch_details {
            self.get_details(&manga_id).await?
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            self.get_chapters(&manga_id).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}/manga/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| {
                    let manga_id = chapter
                        .memo
                        .get(MANGA_ID)
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    Some(format!(
                        "{BASE_URL}/manga/{manga_id}/chapter/{}",
                        chapter.url
                    ))
                })
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let manga_id = chapter
            .memo
            .get(MANGA_ID)
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("missing mangaId in chapter memo".to_owned()))?;
        let url = format!(
            "{API_URL}/manga/{manga_id}/chapters/{}/pages?quality=data",
            chapter.url
        );
        let data: PagesDto = self.get_json(&url).await?;
        Ok(data
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image),
                music_key: None,
            })
            .collect())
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
}
