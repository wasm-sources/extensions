#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod dto;
mod filters;
mod nextjs;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;

use crate::dto::{ImagesDto, MangaListDto, PopularDto, SeriesChapterDto, SeriesDto, SeriesPageDto};
use crate::filters::{filter_list, genre_value, select_index};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const NAME: &str = "Manga168";
const BASE_URL: &str = "https://manga168x.com";
const SOURCE_ID: i64 = 8_294_739_153_755_503_988;
const SEARCH_PAGE_SIZE: usize = 20;

pub struct Manga168 {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl Manga168 {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    async fn get_text(&self, url: String) -> Result<String, SourceError> {
        Ok(self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?
            .text())
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        dto::parse(&self.get_text(url).await?)
    }

    async fn series_page(&self, slug: &str) -> Result<Option<SeriesDto>, SourceError> {
        let html = self.get_text(format!("{BASE_URL}/manga/{slug}")).await?;
        let Some(page) = nextjs::extract_object_with_key(&html, "series") else {
            return Ok(None);
        };
        let parsed: SeriesPageDto =
            serde_json::from_value(page).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(parsed.series.into_iter().find(|series| series.slug == slug))
    }

    async fn catalog(&self) -> Result<Vec<SeriesDto>, SourceError> {
        let html = self.get_text(format!("{BASE_URL}/manga")).await?;
        let Some(page) = nextjs::extract_object_with_key(&html, "series") else {
            return Ok(Vec::new());
        };
        let parsed: SeriesPageDto =
            serde_json::from_value(page).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(parsed.series)
    }

    fn chapter_list(series: &SeriesDto) -> Vec<SChapter> {
        let mut chapters: Vec<SChapter> = series
            .chapters
            .iter()
            .filter_map(|chapter| to_schapter(series, chapter))
            .collect();
        chapters.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
        chapters
    }
}

fn to_schapter(series: &SeriesDto, chapter: &SeriesChapterDto) -> Option<SChapter> {
    let number = chapter.number?;
    if chapter.id.is_empty() {
        return None;
    }
    let mut memo = Map::new();
    memo.insert("mangaId".to_owned(), Value::from(series.id.clone()));
    memo.insert("number".to_owned(), Value::from(number));
    Some(SChapter {
        number: Some(ext_common::metadata::chapter_number_string(number)),
        url: format!("/manga/{}/chapter/{}", series.slug, chapter.id),
        name: chapter
            .title
            .as_deref()
            .filter(|title| !title.is_empty())
            .map_or_else(
                || format!("Chapter {}", display_number(number)),
                str::to_owned,
            ),
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32 (ADR-010)"
        )]
        chapter_number: number as f32,
        date_upload: chapter
            .updated_at
            .as_deref()
            .map_or(0, date::to_epoch_millis),
        memo,
        ..SChapter::default()
    })
}

fn display_number(number: f64) -> String {
    if number % 1.0 == 0.0 {
        format!("{number:.0}")
    } else {
        number.to_string()
    }
}

#[async_trait]
impl Source for Manga168 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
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
        if page > 1 {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let popular: PopularDto = self
            .get_json(format!("{BASE_URL}/api/manga/daily-popular?period=weekly"))
            .await?;
        Ok(MangasPage {
            mangas: popular
                .data
                .iter()
                .map(dto::ApiMangaDto::to_smanga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let listing: MangaListDto = self
            .get_json(format!("{BASE_URL}/api/manga/mangas?page={page}"))
            .await?;
        Ok(MangasPage {
            mangas: listing
                .data
                .iter()
                .map(dto::ApiMangaDto::to_smanga)
                .collect(),
            has_next_page: listing.has_next(page),
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut entries = self.catalog().await?;

        if !query.trim().is_empty() {
            let needle = query.trim().to_lowercase();
            let slug_needle = needle.replace(' ', "-");
            entries.retain(|entry| {
                entry.title.to_lowercase().contains(&needle)
                    || entry.slug.to_lowercase().contains(&slug_needle)
            });
        }

        if let Some(genre) = genre_value(filters) {
            entries.retain(|entry| entry.genres.contains(&genre));
        }

        match select_index(filters, 1) {
            1 => entries.retain(|entry| {
                entry
                    .status
                    .as_deref()
                    .is_some_and(|status| status.eq_ignore_ascii_case("ongoing"))
            }),
            2 => entries.retain(|entry| {
                entry
                    .status
                    .as_deref()
                    .is_some_and(|status| status.eq_ignore_ascii_case("completed"))
            }),
            3 => entries.retain(|entry| {
                entry.status.as_deref().is_some_and(|status| {
                    status.eq_ignore_ascii_case("hiatus") || status.eq_ignore_ascii_case("dropped")
                })
            }),
            _ => {}
        }

        if select_index(filters, 0) == 1 {
            entries.sort_by_key(|entry| std::cmp::Reverse(entry.views_long()));
        } else {
            entries.sort_by_key(|entry| std::cmp::Reverse(entry.updated_millis()));
        }

        let skip = usize::try_from(page.max(1))
            .unwrap_or(1)
            .saturating_sub(1)
            .saturating_mul(SEARCH_PAGE_SIZE);
        let paged: Vec<SManga> = entries
            .iter()
            .skip(skip)
            .take(SEARCH_PAGE_SIZE)
            .map(SeriesDto::to_smanga)
            .collect();
        let total = entries.len();
        let page_size = usize::try_from(page.max(1)).unwrap_or(1) * SEARCH_PAGE_SIZE;
        Ok(MangasPage {
            mangas: paged,
            has_next_page: total > page_size,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga
            .url
            .split("/manga/")
            .nth(1)
            .unwrap_or(&manga.url)
            .split('/')
            .next()
            .unwrap_or_default()
            .to_owned();
        let (mut details, chapter_list) = match self.series_page(&slug).await? {
            Some(series) => {
                let mut details = series.to_smanga_details();
                details.url.clone_from(&manga.url);
                if details.title.as_deref().is_none_or(str::is_empty) {
                    details.title.clone_from(&manga.title);
                }
                let chapter_list = Self::chapter_list(&series);
                (
                    if fetch_details { details } else { manga },
                    if fetch_chapters {
                        chapter_list
                    } else {
                        chapters
                    },
                )
            }
            None => (manga, chapters),
        };
        if fetch_details {
            details.initialized = true;
        }
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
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
        let manga_id = chapter
            .memo
            .get("mangaId")
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("Refresh chapter list".to_owned()))?;
        let number = chapter
            .memo
            .get("number")
            .and_then(Value::as_f64)
            .ok_or_else(|| SourceError::Other("Refresh chapter list".to_owned()))?;
        let chapter_number = display_number(number);
        let images: ImagesDto = self
            .get_json(format!(
                "{BASE_URL}/api/manga/mangas/{manga_id}/{chapter_number}/images?v=2"
            ))
            .await?;
        Ok(images
            .urls(manga_id, &chapter_number)?
            .into_iter()
            .filter(|url| !url.trim().is_empty())
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect())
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

impl Manga168 {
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
    fn formats_whole_numbers_without_a_decimal_part() {
        assert_eq!(display_number(132.0), "132");
        assert_eq!(display_number(132.5), "132.5");
    }

    #[test]
    fn skips_chapters_without_a_number_or_id() {
        let series: SeriesDto = dto::parse(
            r#"{"id":"733483","slug":"s","title":"t","chapters":[
                {"id":"ch-132","number":132.0,"title":"named"},
                {"id":"","number":1.0},
                {"id":"ch-130"}
            ]}"#,
        )
        .unwrap();
        let chapters = Manga168::chapter_list(&series);
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().url, "/manga/s/chapter/ch-132");
        assert_eq!(chapters.first().unwrap().name, "named");
        assert_eq!(
            chapters.first().unwrap().memo.get("mangaId"),
            Some(&Value::from("733483"))
        );
        assert_eq!(
            chapters.first().unwrap().memo.get("number"),
            Some(&Value::from(132.0))
        );
    }
}
