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

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://kodokustudio.com";
const SLUG: &str = "reverend-insanity";
const SOURCE_ID: i64 = 4_730_948_540_511_990_292;
const PREF_SHOW_LOCKED: &str = "pref_show_locked";
const LANG_ORDER: &[&str] = &["en", "ar", "tr", "ru", "vi"];

pub struct Kodokustudio {
    info: SourceInfo,
    net: Net,
    show_locked: Mutex<bool>,
}

impl Kodokustudio {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Kodoku Studio".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Kodoku Studio ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            show_locked: Mutex::new(false),
        }
    }

    fn is_show_locked(&self) -> bool {
        self.show_locked.lock().is_ok_and(|guard| *guard)
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid json: {error}")))
    }

    async fn series_list(&self) -> Result<Vec<SeriesDto>, SourceError> {
        self.get_json(format!("{BASE_URL}/api/series")).await
    }

    async fn series(&self, slug: &str) -> Result<SeriesDto, SourceError> {
        self.get_json(format!("{BASE_URL}/api/series/{slug}")).await
    }

    async fn chapters(&self, slug: &str) -> Result<Vec<ChapterEntryDto>, SourceError> {
        self.get_json(format!("{BASE_URL}/api/series/{slug}/chapters"))
            .await
    }

    async fn popular_manga(&self) -> Result<Vec<SManga>, SourceError> {
        let series = self.series_list().await?;
        let chapters = self.chapters(SLUG).await?;
        let detail = series
            .into_iter()
            .find(|series| series.slug == SLUG)
            .ok_or_else(|| {
                SourceError::Other(
                    "Collection contains no element matching the predicate.".to_owned(),
                )
            })?;
        Ok(languages(&chapters)
            .into_iter()
            .map(|language| detail.to_manga(&language))
            .collect())
    }

    fn preferences_with(&self) -> Vec<Preference> {
        let current = self.is_show_locked();
        vec![Preference::SwitchPreference {
            key: Some(PREF_SHOW_LOCKED.to_owned()),
            title: Some("Show locked chapters".to_owned()),
            summary: Some("Locked chapters require Patreon access to read".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: false,
        }]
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

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeriesDto {
    slug: String,
    title: String,
    description: Option<String>,
    cover_url: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterEntryDto {
    chapter_number: String,
    language_code: String,
    #[serde(default)]
    available: bool,
    uploaded_at: Option<String>,
    available_at: Option<String>,
}

#[derive(serde::Deserialize)]
struct ChapterDetailDto {
    #[serde(default)]
    images: Vec<ImageDto>,
}

#[derive(serde::Deserialize)]
struct ImageDto {
    #[serde(default)]
    sequence: i64,
    url: String,
}

impl SeriesDto {
    fn to_manga(&self, language: &str) -> SManga {
        SManga {
            url: format!("{}/{language}", self.slug),
            title: Some(format!("{} [{}]", self.title, language.to_uppercase())),
            thumbnail_url: self.cover_url.clone(),
            description: self.description.clone(),
            language: Some(language.to_owned()),
            status: 0,
            ..SManga::default()
        }
    }
}

impl ChapterEntryDto {
    fn to_chapter(&self) -> SChapter {
        let prefix = if self.available { "" } else { "🔒 " };
        SChapter {
            url: format!("{}/{}", self.chapter_number, self.language_code),
            name: format!("{prefix}Chapter {}", self.chapter_number),
            chapter_number: self.chapter_number.parse::<f32>().unwrap_or(-1.0),
            number: self
                .chapter_number
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .map(ext_common::metadata::chapter_number_string),
            content_access: if self.available {
                ext_common::api::ContentAccess::Open
            } else {
                ext_common::api::ContentAccess::Locked
            },
            date_upload: parse_instant(
                self.available_at
                    .as_deref()
                    .or(self.uploaded_at.as_deref())
                    .unwrap_or_default(),
            ),
            ..SChapter::default()
        }
    }
}

impl ChapterDetailDto {
    fn into_pages(mut self) -> Vec<Page> {
        self.images.sort_by_key(|image| image.sequence);
        self.images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.url),
                music_key: None,
            })
            .collect()
    }
}

fn languages(chapters: &[ChapterEntryDto]) -> Vec<String> {
    let mut languages: Vec<String> = Vec::new();
    for chapter in chapters {
        if !languages.contains(&chapter.language_code) {
            languages.push(chapter.language_code.clone());
        }
    }
    languages.sort_by_key(|code| {
        LANG_ORDER
            .iter()
            .position(|known| known == code)
            .unwrap_or(usize::MAX)
    });
    languages
}

fn parse_instant(value: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(value).map_or(0, |instant| instant.timestamp_millis())
}

fn manga_parts(url: &str) -> (&str, &str) {
    (
        url.split('/').next().unwrap_or_default(),
        url.split_once('/').map_or("en", |(_, language)| language),
    )
}

fn chapter_urls(chapter_url: &str) -> Result<(String, String), SourceError> {
    chapter_url
        .split_once('/')
        .map(|(number, language)| (number.to_owned(), language.to_owned()))
        .ok_or_else(|| SourceError::Other(format!("invalid chapter url {chapter_url}")))
}

#[async_trait]
impl Source for Kodokustudio {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_with())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut guard) = self.show_locked.lock()
        {
            *guard = enabled;
        }
        Ok(self.preferences_with())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: self.popular_manga().await?,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.popular(page).await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let needle = query.to_lowercase();
        let mangas = self
            .popular_manga()
            .await?
            .into_iter()
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(&needle)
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
        let (slug, lang) = {
            let (slug, lang) = manga_parts(&manga.url);
            (slug.to_owned(), lang.to_owned())
        };
        let mut updated = if fetch_details {
            self.series(&slug).await?.to_manga(&lang)
        } else {
            manga
        };
        let mut list = chapters;
        if fetch_chapters {
            let show_locked = self.is_show_locked();
            list = self
                .chapters(&slug)
                .await?
                .iter()
                .filter(|chapter| {
                    chapter.language_code == lang && (show_locked || chapter.available)
                })
                .map(ChapterEntryDto::to_chapter)
                .collect();
            list.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
        }
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|_| format!("{BASE_URL}/manhwa/{SLUG}"));
        let mut urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            let (number, language) = chapter_urls(&chapter.url)?;
            urls.push(Some(format!("{BASE_URL}/read/{SLUG}/{language}/{number}")));
        }
        Ok((manga_url, urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!(
                "{BASE_URL}/api/series/{SLUG}/chapters/{}",
                chapter.url
            )))
            .await?;
        if response.code == 403 {
            return Ok(Vec::new());
        }
        let detail: ChapterDetailDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid json: {error}")))?;
        Ok(detail.into_pages())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn chapter(
        number: &str,
        language: &str,
        available: bool,
        available_at: &str,
    ) -> ChapterEntryDto {
        ChapterEntryDto {
            chapter_number: number.to_owned(),
            language_code: language.to_owned(),
            available,
            uploaded_at: None,
            available_at: Some(available_at.to_owned()),
        }
    }

    #[test]
    fn languages_are_distinct_and_follow_the_site_order() {
        let chapters = vec![
            chapter("1", "vi", true, "2026-09-15T00:00:00+00:00"),
            chapter("1", "en", true, "2026-09-15T00:00:00+00:00"),
            chapter("2", "ar", true, "2026-09-15T00:00:00+00:00"),
            chapter("3", "xx", true, "2026-09-15T00:00:00+00:00"),
        ];
        assert_eq!(languages(&chapters), ["en", "ar", "vi", "xx"]);
    }

    #[test]
    fn chapters_mark_locked_ones_and_parse_instants() {
        let open = chapter("34", "en", true, "2026-11-21T00:00:00+00:00");
        let locked = chapter("35", "en", false, "2026-11-22T00:00:00+00:00");
        let open = open.to_chapter();
        let locked = locked.to_chapter();
        assert_eq!(open.url, "34/en");
        assert_eq!(open.name, "Chapter 34");
        assert_eq!(open.chapter_number, 34.0);
        assert_eq!(open.date_upload, 1_795_219_200_000);
        assert_eq!(locked.name, "🔒 Chapter 35");
        assert_eq!(parse_instant("nonsense"), 0);
        assert_eq!(
            parse_instant("2026-07-23T12:19:38.509903+00:00"),
            1_784_809_178_509
        );
    }

    #[test]
    fn pages_are_sorted_by_sequence_and_reindexed() {
        let detail: ChapterDetailDto = serde_json::from_str(
            r#"{"images":[{"sequence":2,"url":"c"},{"sequence":0,"url":"a"},{"sequence":1,"url":"b"}]}"#,
        )
        .unwrap();
        let pages = detail.into_pages();
        let urls: Vec<_> = pages
            .iter()
            .map(|page| page.image_url.clone().unwrap_or_default())
            .collect();
        assert_eq!(urls, ["a", "b", "c"]);
        assert_eq!(pages.get(2).unwrap().index, 2);
    }

    #[test]
    fn manga_urls_carry_both_parts() {
        assert_eq!(
            manga_parts("reverend-insanity/en"),
            ("reverend-insanity", "en")
        );
        assert_eq!(
            manga_parts("reverend-insanity"),
            ("reverend-insanity", "en")
        );
        assert_eq!(
            chapter_urls("34/en").unwrap(),
            ("34".to_owned(), "en".to_owned())
        );
        assert!(chapter_urls("34").is_err());
    }
}
