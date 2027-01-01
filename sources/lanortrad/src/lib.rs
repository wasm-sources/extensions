mod dto;
mod js;
mod parse;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;

use crate::dto::SeriesDto;
use crate::parse::{BASE_URL, build_chapters, page_list, parse_page_file, slugify};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 6_624_592_926_208_705_847;
const SERIES_PATH: &str = "js/data/series.js";
const CHAPTERS_PATH: &str = "js/data/chapters.js";

struct ChapterData {
    index: Map<String, Value>,
    page_files: HashMap<String, String>,
}

pub struct LanorTrad {
    info: SourceInfo,
    net: Net,
}

impl LanorTrad {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "LanorTrad".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("LanorTrad ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch_text(&self, url: &str) -> Result<String, SourceError> {
        Ok(self.net.send(Request::get(url)).await?.success()?.text())
    }

    async fn fetch_series(&self) -> Result<Vec<SeriesDto>, SourceError> {
        let body = self
            .fetch_text(&format!("{BASE_URL}/{SERIES_PATH}"))
            .await?;
        let value = js::series_json(&body)?;
        serde_json::from_value(value).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_chapter_data(&self) -> Result<ChapterData, SourceError> {
        let body = self
            .fetch_text(&format!("{BASE_URL}/{CHAPTERS_PATH}"))
            .await?;
        let index = js::chapter_index(&body)?;
        let page_files = js::chapter_page_files(&body)?;
        let index = match index {
            Value::Object(map) => map,
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Array(_) => Map::new(),
        };
        Ok(ChapterData { index, page_files })
    }

    fn to_mangas(series: &[SeriesDto]) -> Vec<SManga> {
        series.iter().map(SeriesDto::to_smanga).collect()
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
impl Source for LanorTrad {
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
        let series = self.fetch_series().await?;
        Ok(MangasPage {
            mangas: Self::to_mangas(&series),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut series = self.fetch_series().await?;
        series.sort_by(|left, right| right.last_update.cmp(&left.last_update));
        Ok(MangasPage {
            mangas: Self::to_mangas(&series),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let series = self.fetch_series().await?;
        let needle = query.to_lowercase();
        let filtered: Vec<SeriesDto> = if query.trim().is_empty() {
            series
        } else {
            series
                .into_iter()
                .filter(|item| item.title.to_lowercase().contains(&needle))
                .collect()
        };
        Ok(MangasPage {
            mangas: Self::to_mangas(&filtered),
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
        let series = if fetch_details || fetch_chapters {
            Some(self.fetch_series().await?)
        } else {
            None
        };
        let chapter_data = if fetch_chapters {
            Some(self.fetch_chapter_data().await?)
        } else {
            None
        };
        let found = series
            .as_ref()
            .and_then(|list| list.iter().find(|item| item.id == manga.url));
        let mut updated = if fetch_details {
            found.map(SeriesDto::to_smanga).ok_or_else(|| {
                SourceError::Other("java.lang.Exception: Manga not found".to_owned())
            })?
        } else {
            manga.clone()
        };
        updated.initialized = true;
        let updated_chapters = if fetch_chapters {
            let data = chapter_data.ok_or_else(|| {
                SourceError::Other("java.lang.Exception: Chapters not found".to_owned())
            })?;
            build_chapters(
                &manga.url,
                &data.index,
                found.map(|item| item.series_type.as_str()),
            )
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/manga/{}/", slugify(&manga.url)));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let data = self.fetch_chapter_data().await?;
        let series_id = chapter
            .url
            .rsplit_once('/')
            .map_or(chapter.url.as_str(), |(head, _)| head);
        let Some(pages_path) = data.page_files.get(series_id) else {
            return Ok(Vec::new());
        };
        let body = self.fetch_text(&format!("{BASE_URL}/{pages_path}")).await?;
        let pages_file = parse_page_file(&body)?;
        Ok(page_list(
            &chapter.url,
            &data.index,
            &data.page_files,
            &pages_file,
        ))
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

fn chapter_url(chapter: &SChapter) -> String {
    let slug = slugify(
        chapter
            .url
            .rsplit_once('/')
            .map_or(chapter.url.as_str(), |(head, _)| head),
    );
    if chapter.name == "Oneshot" {
        format!("{BASE_URL}/manga/{slug}/lecture/")
    } else {
        let number = chapter
            .url
            .rsplit_once('/')
            .map_or(chapter.url.as_str(), |(_, tail)| tail);
        format!("{BASE_URL}/manga/{slug}/chapitre-{number}/")
    }
}
