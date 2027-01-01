#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    ChaptersDto, DetailsDto, MEMO_ID, MEMO_SLUG, PagesDto, TagDto, WorkDto, WorksDto,
};
use crate::filters::{filter_list, query_params};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://lesporoiniens.org";
const API_URL: &str = "https://api.lesporoiniens.org";
const SOURCE_ID: i64 = 7_783_284_177_278_678_538;

pub struct LesPoroiniens {
    info: SourceInfo,
    net: Net,
    tags: Mutex<Option<Vec<TagDto>>>,
}

impl LesPoroiniens {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Les Poroiniens".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Les Poroiniens ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            tags: Mutex::new(None),
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_works(
        &self,
        page: i32,
        params: &[(String, String)],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/works"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("type", "manga");
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("limit", "24");
            for (key, value) in params {
                pairs.append_pair(key, value);
            }
        }
        let works: WorksDto = self.get_json(url.to_string()).await?;
        Ok(works.into_mangas_page())
    }

    async fn get_details(&self, slug: &str) -> Result<SManga, SourceError> {
        let details: DetailsDto = self.get_json(format!("{API_URL}/works/{slug}")).await?;
        Ok(details.into_smanga())
    }

    async fn get_chapters(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let chapters: ChaptersDto = self
            .get_json(format!("{API_URL}/works/{slug}/chapters?order=desc"))
            .await?;
        Ok(chapters.into_schapters(slug))
    }

    async fn get_slug(&self, manga: &SManga) -> Result<String, SourceError> {
        if let Some(slug) = manga
            .memo
            .get(MEMO_SLUG)
            .and_then(serde_json::Value::as_str)
        {
            return Ok(slug.to_owned());
        }
        let mut page = 1;
        loop {
            let works = self
                .get_works(page, &[("sort".to_owned(), "title".to_owned())])
                .await?;
            if let Some(found) = works.mangas.into_iter().find(|item| item.url == manga.url)
                && let Some(slug) = found
                    .memo
                    .get(MEMO_SLUG)
                    .and_then(serde_json::Value::as_str)
            {
                return Ok(slug.to_owned());
            }
            if !works.has_next_page {
                break;
            }
            page += 1;
        }
        Err(SourceError::Other(
            "Cette série n'est plus sur le site".to_owned(),
        ))
    }

    pub async fn related_manga(&self, manga: &SManga) -> Result<Vec<SManga>, SourceError> {
        let slug = self.get_slug(manga).await?;
        let works: Vec<WorkDto> = self
            .get_json(format!("{API_URL}/works/{slug}/similar?limit=6"))
            .await?;
        Ok(works.into_iter().map(WorkDto::into_smanga).collect())
    }

    fn tags_snapshot(&self) -> Option<Vec<TagDto>> {
        self.tags.lock().ok().and_then(|guard| guard.clone())
    }

    fn extract_slug(url: &Url) -> Option<String> {
        if url.host_str() != Some("lesporoiniens.org") {
            return None;
        }
        url.path_segments()?
            .find(|segment| !segment.is_empty() && *segment != "oeuvres")
            .map(str::to_owned)
    }
}

#[async_trait]
impl Source for LesPoroiniens {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(tags) = self.tags_snapshot() {
            return Ok(filter_list(Some(&tags)));
        }
        match self
            .get_json::<Vec<TagDto>>(format!("{API_URL}/tags"))
            .await
        {
            Ok(tags) => {
                if let Ok(mut guard) = self.tags.lock() {
                    *guard = Some(tags.clone());
                }
                Ok(filter_list(Some(&tags)))
            }
            Err(_) => Ok(filter_list(None)),
        }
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
        self.get_works(page, &[("sort".to_owned(), "popular".to_owned())])
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_works(page, &[("sort".to_owned(), "latest".to_owned())])
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        if let Ok(url) = Url::parse(trimmed)
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = match Self::extract_slug(&url) {
                Some(slug) => vec![self.get_details(&slug).await?],
                None => Vec::new(),
            };
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let tags = self.tags_snapshot();
        let mut params = Vec::new();
        if !trimmed.is_empty() {
            params.push(("q".to_owned(), trimmed.to_owned()));
        }
        params.extend(query_params(filters, tags.as_deref()));
        self.get_works(page, &params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = self.get_slug(&manga).await?;
        let manga = if fetch_details {
            self.get_details(&slug).await?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.get_chapters(&slug).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let id = chapter
            .memo
            .get(MEMO_ID)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SourceError::Other("Actualisez la liste des chapitres".to_owned()))?;
        let pages: PagesDto = self.get_json(format!("{API_URL}/chapters/{id}")).await?;
        Ok(pages
            .pages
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

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga
            .and_then(|item| item.memo.get(MEMO_SLUG))
            .and_then(serde_json::Value::as_str)
            .map(|slug| format!("{BASE_URL}/oeuvres/{slug}"));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                let slug = chapter
                    .memo
                    .get(MEMO_SLUG)
                    .and_then(serde_json::Value::as_str)?;
                let id = chapter
                    .memo
                    .get(MEMO_ID)
                    .and_then(serde_json::Value::as_str)?;
                Some(format!("{BASE_URL}/oeuvres/{slug}/chapitre/id/{id}"))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(Url::parse(url).is_ok_and(|parsed| Self::extract_slug(&parsed).is_some()))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let parsed = Url::parse(url).map_err(|_error| SourceError::NotFound)?;
        let slug = Self::extract_slug(&parsed).ok_or(SourceError::NotFound)?;
        let manga = self.get_details(&slug).await?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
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
