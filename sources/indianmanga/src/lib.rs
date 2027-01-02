mod dto;
mod filters;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, Request,
    SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, nextjs};
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterListResponseDto, ChapterPanelsPropsDto, MangaDto, MangaListResponseDto};

const BASE_URL: &str = "https://indianmanga.com";
const SOURCE_ID: i64 = 1_782_656_309_075_563_584;
const PAGE_SIZE: usize = 24;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct IndianManga {
    info: SourceInfo,
    net: Net,
    clock: Clock,
}

impl IndianManga {
    pub fn new(net: Net, clock: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "IndianManga".to_owned(),
                lang: "all".to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: "IndianManga (ALL)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            clock,
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: Url) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        serde_json::from_slice(&response.body).map_err(|err| SourceError::Other(err.to_string()))
    }

    async fn fetch_manga_list(&self, page: i32, sort: &str) -> Result<MangasPage, SourceError> {
        let offset = usize::try_from(page.saturating_sub(1))
            .unwrap_or(0)
            .saturating_mul(PAGE_SIZE);
        let mut url = Url::parse(&format!("{BASE_URL}/api/manga"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        url.query_pairs_mut()
            .append_pair("limit", &PAGE_SIZE.to_string())
            .append_pair("offset", &offset.to_string())
            .append_pair("sort", sort);
        self.parse_manga_page(url, offset).await
    }

    async fn parse_manga_page(&self, url: Url, offset: usize) -> Result<MangasPage, SourceError> {
        let response: MangaListResponseDto = self.get_json(url).await?;
        let count = response.items.len();
        let mangas = response.items.iter().map(MangaDto::to_smanga).collect();
        let has_next_page = offset + count < response.total && count > 0;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn fetch_manga_details(&self, slug: &str) -> Result<SManga, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/api/manga"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
            .push(slug);
        let dto: MangaDto = self.get_json(url).await?;
        Ok(dto.to_smanga())
    }

    async fn fetch_chapter_list(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/api/manga"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
            .push(slug)
            .push("chapters");
        url.query_pairs_mut().append_pair("limit", "500");
        let response: ChapterListResponseDto = self.get_json(url).await?;
        let now_ms = (self.clock)();
        let mut items: Vec<_> = response
            .items
            .into_iter()
            .filter(|item| !item.is_hidden)
            .collect();
        items.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
        Ok(items
            .iter()
            .map(|item| item.to_schapter(slug, now_ms))
            .collect())
    }

    async fn by_url(&self, raw: &str) -> Result<MangasPage, SourceError> {
        let Ok(url) = Url::parse(raw) else {
            return Ok(MangasPage::default());
        };
        if url.host_str() != Some("indianmanga.com") {
            return Ok(MangasPage::default());
        }
        let segments: Vec<_> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first().copied() != Some("manga") {
            return Ok(MangasPage::default());
        }
        let Some(slug) = segments
            .get(1)
            .copied()
            .filter(|value| !value.trim().is_empty())
        else {
            return Ok(MangasPage::default());
        };
        let mut manga = self.fetch_manga_details(slug).await?;
        manga.initialized = true;
        Ok(MangasPage {
            mangas: vec![manga],
            has_next_page: false,
        })
    }
}

#[async_trait]
impl Source for IndianManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_manga_list(page, "popular").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_manga_list(page, "newest").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(raw) = query.strip_prefix("url:") {
            return self.by_url(raw).await;
        }
        let offset = usize::try_from(page.saturating_sub(1))
            .unwrap_or(0)
            .saturating_mul(PAGE_SIZE);
        let mut url = Url::parse(&format!("{BASE_URL}/api/manga"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs
                .append_pair("limit", &PAGE_SIZE.to_string())
                .append_pair("offset", &offset.to_string());
            let trimmed = query.trim();
            if !trimmed.is_empty() {
                pairs.append_pair("q", trimmed);
            }
        }
        filters::apply_filters(&mut url, filters);
        self.parse_manga_page(url, offset).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.clone();
        let manga = if fetch_details {
            let mut details = self.fetch_manga_details(&slug).await?;
            details.initialized = true;
            details
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.fetch_chapter_list(&slug).await?
        } else {
            chapters
        };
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
        let manga_url = manga.map(|m| format!("{BASE_URL}/manga/{}", m.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(&chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(chapter_url(&chapter.url)))
            .await?
            .success()?;
        let content_type = response.header("content-type").unwrap_or("text/html");
        let props: Option<ChapterPanelsPropsDto> = nextjs::extract_optional(
            content_type,
            &response.body,
            |value| matches!(value, Value::Object(map) if matches!(map.get("panels"), Some(Value::Array(_)))),
        )?;
        let mut panels = props.map_or_else(Vec::new, |dto| dto.panels);
        panels.sort_by_key(|panel| panel.panel_order);
        Ok(panels
            .into_iter()
            .enumerate()
            .map(|(index, panel)| {
                let image_url = if panel.image_url.starts_with('/') {
                    format!("{BASE_URL}{}", panel.image_url)
                } else {
                    panel.image_url
                };
                Page {
                    index: i32::try_from(index).unwrap_or(0),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                }
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        _progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page.image_url.as_deref().ok_or(SourceError::Unsupported)?;
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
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
        _index: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

fn chapter_url(url: &str) -> String {
    let (slug, number) = url.rsplit_once('/').unwrap_or((url, ""));
    format!("{BASE_URL}/manga/{slug}/chapter/{number}")
}

pub fn build_default(net: Net, clock: Clock) -> Arc<dyn Source> {
    Arc::new(IndianManga::new(net, clock))
}
