mod dto;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{Chapter, Pages, Series};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://insanoslibrary.com";
const PREF_SHOW_PAID: &str = "show_paid_chapters";

pub struct Insanosscan {
    info: SourceInfo,
    net: Net,
    show_paid: Mutex<bool>,
}

impl Insanosscan {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 4_982_291_187_322_723_927,
                name: "InsanosScan".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("InsanosScan ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            show_paid: Mutex::new(false),
        }
    }

    fn shows_paid(&self) -> bool {
        self.show_paid.lock().is_ok_and(|guard| *guard)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_SHOW_PAID.to_owned()),
            title: Some("Mostrar capítulos de pago".to_owned()),
            summary: Some("Incluye capítulos que requieren monedas para leer".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.shows_paid()),
            default: false,
        }]
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid JSON: {error}")))
    }

    async fn fetch_series(&self) -> Result<Vec<Series>, SourceError> {
        self.get_json(format!("{BASE_URL}/series")).await
    }

    async fn fetch_details(&self, id: &str) -> Result<Series, SourceError> {
        self.get_json(format!("{BASE_URL}/series/{id}")).await
    }

    async fn fetch_chapters(&self, id: &str) -> Result<Vec<Chapter>, SourceError> {
        self.get_json(format!("{BASE_URL}/series/{id}/chapters"))
            .await
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let Some(series_id) = segments
            .get(1)
            .filter(|segment| segment.parse::<i64>().is_ok())
        else {
            return Ok(None);
        };
        let manga = SManga {
            url: (*series_id).to_owned(),
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/serie/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        let mut parts = chapter.url.split('/');
        let series_id = parts.next().unwrap_or_default();
        let chapter_id = parts.next().unwrap_or_default();
        format!("{BASE_URL}/reader?series={series_id}&chapter={chapter_id}")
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
impl Source for Insanosscan {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut guard) = self.show_paid.lock()
        {
            *guard = enabled;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.search(0, "", &[]).await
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
        let mangas = self
            .fetch_series()
            .await?
            .iter()
            .map(|series| series.to_s_manga(BASE_URL))
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .is_some_and(|title| title.contains(query))
            })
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
        let mut details = if fetch_details {
            self.fetch_details(&manga.url).await?.to_s_manga(BASE_URL)
        } else {
            manga.clone()
        };
        details.initialized = true;
        let chapters = if fetch_chapters {
            let mut chapters: Vec<SChapter> = self
                .fetch_chapters(&manga.url)
                .await?
                .iter()
                .filter_map(|chapter| chapter.to_s_chapter(self.shows_paid()))
                .collect();
            chapters.reverse();
            chapters
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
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
        let mut parts = chapter.url.split('/');
        let series_id = parts
            .next()
            .ok_or_else(|| SourceError::Other("invalid chapter URL".to_owned()))?;
        let chapter_id = parts
            .next()
            .ok_or_else(|| SourceError::Other("invalid chapter URL".to_owned()))?;
        let pages: Pages = self
            .get_json(format!(
                "{BASE_URL}/series/{series_id}/chapters/{chapter_id}/pages"
            ))
            .await?;
        Ok(pages
            .pages
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(if url.starts_with('/') {
                    format!("{BASE_URL}{url}")
                } else {
                    url.clone()
                }),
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
