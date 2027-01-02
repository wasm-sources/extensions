use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use url::Url;

use crate::dto::{ChapterDto, DataDto, ListDto, MangaDto, ReaderDto};
use crate::filters::{apply_filters, build_filters};

#[derive(Clone, Copy)]
pub(crate) struct ZonatmoConfig {
    pub(crate) id: i64,
    pub(crate) name: &'static str,
    pub(crate) lang: &'static str,
    pub(crate) base_url: &'static str,
}

pub struct Zonatmo {
    info: SourceInfo,
    base_url: &'static str,
    net: Net,
    host: String,
}

impl Zonatmo {
    pub(crate) fn new(config: ZonatmoConfig, net: Net) -> Self {
        let host = Url::parse(config.base_url)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_default();
        let display_name = format!("{} ({})", config.name, config.lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: config.id,
                name: config.name.to_owned(),
                lang: config.lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name,
                base_url: Some(config.base_url.to_owned()),
                home_url: Some(config.base_url.to_owned()),
            },
            base_url: config.base_url,
            net,
            host,
        }
    }

    fn api_url(&self) -> String {
        format!("{}/wp-api/api", self.base_url)
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json decode failed: {error}")))
    }

    async fn get_manga_list(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let list: DataDto<ListDto<MangaDto>> = self.get_json(url.as_str()).await?;
        Ok(MangasPage {
            mangas: list
                .data
                .items
                .iter()
                .map(|item| item.to_s_manga(self.base_url, false))
                .collect(),
            has_next_page: list.data.pagination.has_next,
        })
    }

    async fn get_manga_details(&self, slug: &str) -> Result<SManga, SourceError> {
        let url = format!("{}/single/manga/{slug}", self.api_url());
        let dto: DataDto<MangaDto> = self.get_json(&url).await?;
        Ok(dto.data.to_s_manga(self.base_url, true))
    }

    async fn get_chapter_page(
        &self,
        manga_slug: &str,
        page: i32,
    ) -> Result<ListDto<ChapterDto>, SourceError> {
        let url = format!(
            "{}/single/manga/{manga_slug}/chapters?page={page}&order=desc",
            self.api_url()
        );
        let dto: DataDto<ListDto<ChapterDto>> = self.get_json(&url).await?;
        Ok(dto.data)
    }

    async fn get_chapter_list(&self, manga_slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let first_page = self.get_chapter_page(manga_slug, 1).await?;
        let total_pages = first_page.pagination.total_pages;
        let mut chapters: Vec<SChapter> = first_page
            .items
            .iter()
            .map(|item| item.to_s_chapter(manga_slug))
            .collect();
        for page in 2..=total_pages {
            let next_page = self.get_chapter_page(manga_slug, page).await?;
            chapters.extend(
                next_page
                    .items
                    .iter()
                    .map(|item| item.to_s_chapter(manga_slug)),
            );
        }
        Ok(chapters)
    }

    fn extract_slug(&self, url: &str) -> Option<String> {
        let parsed = Url::parse(url).ok()?;
        let host = parsed.host_str()?.trim_start_matches("www.");
        if host != self.host {
            return None;
        }
        let mut segments = parsed.path_segments()?;
        let first = segments.next()?;
        if first != "manga" {
            return None;
        }
        let slug = segments.next()?;
        (!slug.is_empty()).then(|| slug.to_owned())
    }
}

#[async_trait]
impl Source for Zonatmo {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{}/tops/views/month", self.api_url()))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("postsPerPage", "50");
        self.get_manga_list(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{}/listing/manga", self.api_url()))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut params = vec![
            ("page".to_owned(), page.to_string()),
            ("postsPerPage".to_owned(), "30".to_owned()),
            ("search".to_owned(), query.to_owned()),
        ];
        apply_filters(filters, &mut params);
        {
            let mut pairs = url.query_pairs_mut();
            for (key, value) in &params {
                pairs.append_pair(key, value);
            }
        }
        self.get_manga_list(&url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        details: bool,
        chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.clone();
        let updated_manga = if details {
            self.get_manga_details(&slug).await?
        } else {
            manga
        };
        let updated_chapters = if chapters_requested {
            self.get_chapter_list(&slug).await?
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
        let manga_url = manga.map(|item| format!("{}/manga/{}", self.base_url, item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{}/manga/{}", self.base_url, chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{}/single/manga/{}", self.api_url(), chapter.url);
        let dto: DataDto<ReaderDto> = self.get_json(&url).await?;
        Ok(dto.data.chapter.to_pages())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let image = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(tx) = progress {
            let _sent = tx.send(100).await;
        }
        Ok(image)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(self.extract_slug(url).is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let Some(slug) = self.extract_slug(url) else {
            return Err(SourceError::Unsupported);
        };
        let manga = self.get_manga_details(&slug).await?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }
}
