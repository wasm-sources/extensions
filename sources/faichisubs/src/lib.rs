mod dto;
mod markdown;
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
use url::Url;

use crate::dto::{ChapterDataDto, SeriesDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://faichisubs.com";

pub struct FaichiSubs {
    info: SourceInfo,
    net: Net,
}

impl FaichiSubs {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 8_160_196_832_207_812_846,
                name: "FaichiSubs".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("FaichiSubs ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch_series(&self) -> Result<Vec<SeriesDto>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/api/series")))
            .await?
            .success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid series JSON: {error}")))
    }

    async fn fetch_chapter_data(
        &self,
        key: &str,
        number: &str,
    ) -> Result<ChapterDataDto, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/api/manga/{key}/{number}")))
            .await?
            .success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid chapter JSON: {error}")))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Ok(base) = Url::parse(BASE_URL) else {
            return Ok(None);
        };
        let host = url.host_str().unwrap_or_default();
        if host.strip_prefix("www.").unwrap_or(host) != base.host_str().unwrap_or_default() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if !matches!(segments.first(), Some(&"detay" | &"oku")) {
            return Ok(None);
        }
        let Some(key) = segments
            .get(1)
            .and_then(|segment| segment.rsplit('-').next())
        else {
            return Ok(None);
        };
        let Some(series) = self
            .fetch_series()
            .await?
            .into_iter()
            .find(|series| series.key() == key)
        else {
            return Ok(None);
        };
        let update = self
            .manga_update(series.to_s_manga(), Vec::new(), true, false)
            .await?;
        Ok(Some(update.manga))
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

fn is_web_url(query: &str) -> Option<Url> {
    Url::parse(query)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

#[async_trait]
impl Source for FaichiSubs {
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
        let mut series: Vec<SeriesDto> = self
            .fetch_series()
            .await?
            .into_iter()
            .filter(SeriesDto::is_manga)
            .collect();
        series.sort_by_key(|series| std::cmp::Reverse(series.view_count()));
        Ok(MangasPage {
            mangas: series.iter().map(SeriesDto::to_s_manga).collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = is_web_url(query) {
            let mangas = self.get_manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let query = query.trim();
        Ok(MangasPage {
            mangas: self
                .fetch_series()
                .await?
                .iter()
                .filter(|series| series.is_manga() && series.matches(query))
                .map(SeriesDto::to_s_manga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let key = manga
            .url
            .rsplit('-')
            .next()
            .unwrap_or(&manga.url)
            .to_owned();
        let series = self
            .fetch_series()
            .await?
            .into_iter()
            .find(|series| series.key() == key)
            .ok_or_else(|| {
                SourceError::Other(
                    "java.util.NoSuchElementException: Collection contains no element matching the predicate."
                        .to_owned(),
                )
            })?;
        let Some(number) = series.first_episode().map(dto::EpisodeNumberDto::number) else {
            let mut details = series.to_s_manga();
            details.initialized = true;
            return Ok(MangaUpdate {
                manga: details,
                chapters: Vec::new(),
                related: None,
            });
        };
        let data = self.fetch_chapter_data(&key, &number).await?;
        let mut details = data.series.to_s_manga();
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: data.series.to_s_chapters(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let rest = chapter.url.strip_prefix("/oku/").unwrap_or(&chapter.url);
        let mut parts = rest.split('/');
        let path_key = parts.next().unwrap_or_default();
        let number = parts
            .next()
            .ok_or_else(|| SourceError::Other("invalid chapter URL".to_owned()))?;
        let key = path_key.rsplit('-').next().unwrap_or(path_key);
        let data = self.fetch_chapter_data(key, number).await?;
        let mut pages = data.manga_pages;
        pages.sort_by_key(|page| page.page_order);
        Ok(pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.image_url.clone()),
                music_key: None,
            })
            .collect())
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}
