#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod dto;
mod filters;
mod markdown;
mod query;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ComicDetailDto, ListResponseDto, ReaderDto, ResponseDto};
use crate::filters::{filter_list, sort_value};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const NAME: &str = "ManhwaH";
const BASE_URL: &str = "https://manhwah.com";
const SOURCE_ID: i64 = 3_556_998_591_219_610_081;
const PAGE_LIMIT: i32 = 24;
const PREF_RAW_CHAPTERS: &str = "pref_raw_chapters";
const RAWS_WITHOUT_TRANSLATIONS: &str = "untranslated";
const RAWS_ALWAYS: &str = "always";
const RAWS_NEVER: &str = "never";

pub struct Manhwah {
    info: SourceInfo,
    net: Net,
    raws: std::sync::Mutex<String>,
    _now: Clock,
}

impl Manhwah {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            raws: std::sync::Mutex::new(RAWS_WITHOUT_TRANSLATIONS.to_owned()),
            _now: now,
        }
    }

    fn raws_mode(&self) -> String {
        self.raws.lock().map_or_else(
            |_| RAWS_WITHOUT_TRANSLATIONS.to_owned(),
            |mode| mode.clone(),
        )
    }

    fn api_url(path: &str) -> String {
        format!("{BASE_URL}/api/{path}")
    }

    fn append_query(url: &mut String, name: &str, value: &str) {
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str(name);
        url.push('=');
        url.push_str(&crate::query::query_encode(value));
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let request = Request::get(url).header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        dto::parse(&response.text())
    }

    async fn search_comics(
        &self,
        page: i32,
        sort: &str,
        query: &str,
        genres: &[String],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Self::api_url("comics");
        Self::append_query(&mut url, "page", &page.to_string());
        Self::append_query(&mut url, "limit", &PAGE_LIMIT.to_string());
        Self::append_query(&mut url, "sort", sort);
        if !query.trim().is_empty() {
            Self::append_query(&mut url, "search", query.trim());
        }
        if !genres.is_empty() {
            Self::append_query(&mut url, "genres", &genres.join(","));
        }
        let result: ListResponseDto = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: result.data.iter().map(dto::ComicDto::to_smanga).collect(),
            has_next_page: result.meta.page < result.meta.total_pages,
        })
    }

    async fn fetch_comic(&self, id: &str) -> Result<ComicDetailDto, SourceError> {
        let response: ResponseDto<ComicDetailDto> = self
            .get_json(Self::api_url(&format!("comics/{id}")))
            .await?;
        Ok(response.data)
    }

    async fn fetch_chapter(&self, id: &str) -> Result<ReaderDto, SourceError> {
        let response: ResponseDto<ReaderDto> = self
            .get_json(Self::api_url(&format!("chapters/{id}")))
            .await?;
        Ok(response.data)
    }
}

#[async_trait]
impl Source for Manhwah {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::ListPreference {
            key: Some(PREF_RAW_CHAPTERS.to_owned()),
            title: Some("Raw chapters".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.raws_mode()),
            default: Some(RAWS_WITHOUT_TRANSLATIONS.to_owned()),
            entries: vec![
                "Only for titles without translated chapters, like the site".to_owned(),
                "Always, labelled Raw".to_owned(),
                "Never".to_owned(),
            ],
            entry_values: vec![
                RAWS_WITHOUT_TRANSLATIONS.to_owned(),
                RAWS_ALWAYS.to_owned(),
                RAWS_NEVER.to_owned(),
            ],
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
            && matches!(
                text.as_str(),
                RAWS_WITHOUT_TRANSLATIONS | RAWS_ALWAYS | RAWS_NEVER
            )
            && let Ok(mut guard) = self.raws.lock()
        {
            *guard = text;
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_comics(page, "popular", "", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_comics(page, "latest", "", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = sort_value(filters);
        self.search_comics(page, &sort, query, &[]).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let comic = self.fetch_comic(&manga.url).await?;
        let show_raws = match self.raws_mode().as_str() {
            RAWS_ALWAYS => true,
            RAWS_NEVER => false,
            _ => comic.chapters.is_empty(),
        };
        let mut chapters: Vec<SChapter> = comic
            .chapters
            .iter()
            .map(|chapter| chapter.to_schapter(false))
            .collect();
        if show_raws {
            chapters.extend(
                comic
                    .raw_chapters
                    .iter()
                    .map(|chapter| chapter.to_schapter(true)),
            );
        }
        chapters.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
        let mut details = comic.to_smanga();
        details.initialized = true;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/title-detail/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/chapter-detail/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let reader = self.fetch_chapter(&chapter.url).await?;
        let mut pages = reader.pages;
        pages.sort_by_key(|page| page.page_order);
        pages
            .iter()
            .enumerate()
            .map(|(index, page)| {
                let mut url = Url::parse(&page.image_url)
                    .map_err(|error| SourceError::Other(error.to_string()))?;
                let fragment = page.backup_url.as_deref().and_then(|backup| {
                    Url::parse(backup)
                        .ok()
                        .map(|url| url.host_str().unwrap_or_default().to_owned())
                });
                url.set_fragment(fragment.as_deref());
                Ok(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(url.into()),
                    music_key: None,
                })
            })
            .collect()
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("page has no image url".to_owned()))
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
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

impl Manhwah {
    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_api_urls_by_concatenation() {
        assert_eq!(
            Manhwah::api_url("comics/685155e6702284f834178607"),
            "https://manhwah.com/api/comics/685155e6702284f834178607"
        );
        assert_eq!(
            Manhwah::api_url("chapters/6b12f61b4ed36e481ab62a0f"),
            "https://manhwah.com/api/chapters/6b12f61b4ed36e481ab62a0f"
        );
    }

    #[test]
    fn appends_query_parameters_in_order() {
        let mut url = Manhwah::api_url("comics");
        Manhwah::append_query(&mut url, "page", "2");
        Manhwah::append_query(&mut url, "limit", "24");
        Manhwah::append_query(&mut url, "search", "a b");
        assert_eq!(
            url,
            "https://manhwah.com/api/comics?page=2&limit=24&search=a%20b"
        );
    }
}
