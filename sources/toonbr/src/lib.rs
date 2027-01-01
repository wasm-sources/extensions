mod dto;
mod filters;
mod settings;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::Map;
use tokio::sync::mpsc::Sender;

use crate::dto::{Chapter, Manga, MangaList};
use crate::settings::Settings;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://beta.toonbr.com";
const API_URL: &str = "https://api.toonbr.com";
const CDN_URL: &str = "https://cdn2.toonbr.com";
const SOURCE_ID: i64 = 534_693_024_654_050_396;
const PAGE_LIMIT: i32 = 150;

fn status_of(status: Option<&str>) -> i32 {
    match status {
        Some("ONGOING") => 1,
        Some("COMPLETED") => 2,
        _ => 0,
    }
}

fn to_smanga(manga: &Manga) -> SManga {
    SManga {
        url: format!("/manga/{}", manga.slug),
        title: Some(manga.title.clone()),
        thumbnail_url: manga
            .cover_image
            .as_ref()
            .map(|cover| format!("{CDN_URL}{cover}")),
        description: manga.description.clone(),
        status: status_of(manga.status.as_deref()),
        ..SManga::default()
    }
}

fn format_number(value: f32) -> String {
    if value.fract() == 0.0 {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "the value is a whole number after the fract check"
        )]
        let number = value as i64;
        number.to_string()
    } else {
        value.to_string()
    }
}

fn to_schapter(chapter: &Chapter) -> SChapter {
    SChapter {
        url: format!("/chapter/{}", chapter.id),
        name: chapter.number.map_or_else(
            || chapter.title.clone(),
            |number| format!("Capítulo {}", format_number(number)),
        ),
        chapter_number: chapter.number.unwrap_or(0.0),
        scanlator: None,
        date_upload: chapter
            .created_at
            .as_deref()
            .and_then(parse_iso)
            .unwrap_or(0),
        memo: Map::new(),
        ..Default::default()
    }
}

fn parse_iso(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value.trim())
        .ok()
        .map(|moment| moment.timestamp_millis())
}

pub struct Toonbr {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    settings: Settings,
}

impl Toonbr {
    fn last_segment(value: &str) -> &str {
        value.rsplit('/').next().unwrap_or(value)
    }

    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ToonBr".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("ToonBr ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            settings: Settings::new(),
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn manga_web_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_web_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/read/{}", Self::last_segment(&chapter.url))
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
impl Source for Toonbr {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.settings.preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.settings.set(position, value);
        Ok(self.settings.preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mangas: Vec<Manga> = self
            .get_json(&format!("{API_URL}/api/manga/popular?limit={PAGE_LIMIT}"))
            .await?;
        Ok(MangasPage {
            mangas: mangas.iter().map(to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mangas: Vec<Manga> = self
            .get_json(&format!("{API_URL}/api/manga/latest?limit={PAGE_LIMIT}"))
            .await?;
        Ok(MangasPage {
            mangas: mangas.iter().map(to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = format!("{API_URL}/api/manga?page={page}&limit={PAGE_LIMIT}");
        if !query.trim().is_empty() {
            url.push_str("&search=");
            url.push_str(query);
        }
        if let Some(category) = filters::selected_category(changes) {
            url.push_str("&categoryId=");
            url.push_str(category);
        }
        let result: MangaList = self.get_json(&url).await?;
        Ok(MangasPage {
            mangas: result.data.iter().map(to_smanga).collect(),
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
        let slug = Self::last_segment(&manga.url);
        let manga_dto: Manga = self
            .get_json(&format!("{API_URL}/api/manga/{slug}"))
            .await?;
        let mut details = to_smanga(&manga_dto);
        details.initialized = true;
        let mut chapters: Vec<SChapter> = manga_dto
            .chapters
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(to_schapter)
            .collect();
        chapters.sort_by(|left, right| {
            right
                .chapter_number
                .partial_cmp(&left.chapter_number)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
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
        let manga_url = manga.map(Self::manga_web_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_web_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_id = Self::last_segment(&chapter.url);
        let chapter_dto: Chapter = self
            .get_json(&format!("{API_URL}/api/chapter/{chapter_id}"))
            .await?;
        Ok(chapter_dto
            .pages
            .as_deref()
            .unwrap_or_default()
            .iter()
            .enumerate()
            .filter_map(|(index, page)| {
                page.image_url.as_ref().map(|image| Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(format!("{CDN_URL}{image}")),
                    music_key: None,
                })
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Other("missing page image".to_owned())),
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_names_use_the_number() {
        let chapter = Chapter {
            id: "abc".to_owned(),
            title: "Cap.01".to_owned(),
            number: Some(45.0),
            created_at: Some("2025-11-05T21:17:00.489Z".to_owned()),
            pages: None,
        };
        let converted = to_schapter(&chapter);
        assert_eq!(converted.name, "Capítulo 45");
        assert_eq!(converted.chapter_number, 45.0);
        assert_eq!(converted.date_upload, 1_762_377_420_489);
    }

    #[test]
    fn fractional_numbers_keep_their_decimals() {
        assert_eq!(format_number(44.5), "44.5");
        assert_eq!(format_number(45.0), "45");
    }

    #[test]
    fn manga_urls_and_covers_are_built_from_the_slug() {
        let manga = Manga {
            title: "T".to_owned(),
            slug: "slug".to_owned(),
            description: Some("D".to_owned()),
            status: Some("ONGOING".to_owned()),
            cover_image: Some("/cover.webp".to_owned()),
            chapters: None,
        };
        let converted = to_smanga(&manga);
        assert_eq!(converted.url, "/manga/slug");
        assert_eq!(
            converted.thumbnail_url.as_deref(),
            Some("https://cdn2.toonbr.com/cover.webp")
        );
        assert_eq!(converted.status, 1);
    }
}
