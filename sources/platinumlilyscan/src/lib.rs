mod dto;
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

use crate::dto::{ChapterDto, SeriesDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://platinumlilyscan.com";
const SOURCE_ID: i64 = 5_939_158_356_306_781_713;
const SOURCE_NAME: &str = "Platinum Lily Scan";

const TYPES: &[&str] = &[
    "Todos",
    "Manga",
    "Manhwa",
    "Manhua",
    "Doujinshi",
    "One-Shot",
];
const STATUSES: &[&str] = &["Todos", "Publicándose", "Finalizado", "Hiatus"];
const RATINGS: &[&str] = &["Todos", "Seguro", "Sugestivo", "NSFW"];
const GENRE_LABELS: &[&str] = &[
    "Todos",
    "Acción",
    "Apocalíptico",
    "Aventura",
    "Ciencia Ficción",
    "Cocina",
    "Comedia",
    "Drama",
    "Ecchi",
    "Escolar",
    "Fantasía",
    "Histórico",
    "Horror",
    "Isekai",
    "Magia",
    "Mecha",
    "Misterio",
    "Música",
    "Psicológico",
    "Romance",
    "Slice of Life",
    "Sobrenatural",
    "Supervivencia",
    "Tragedia",
    "Vampiros",
    "Yuri",
];

pub struct PlatinumLilyScan {
    info: SourceInfo,
    net: Net,
}

impl PlatinumLilyScan {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: SOURCE_ID,
            name: SOURCE_NAME.to_owned(),
            lang: lang.to_owned(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
            base_url: Some(BASE_URL.to_owned()),
            home_url: Some(BASE_URL.to_owned()),
        };
        Self { info, net }
    }

    fn series_url(slug: &str) -> String {
        format!("{BASE_URL}/api/series/{slug}")
    }

    async fn fetch_series(&self) -> Result<Vec<SeriesDto>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/api/series")))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid series json: {error}")))
    }

    async fn fetch_series_by_slug(&self, slug: &str) -> Result<SeriesDto, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::series_url(slug)))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid series json: {error}")))
    }

    fn select(value: Option<i32>, labels: &[&'static str]) -> Option<&'static str> {
        value
            .and_then(|index| usize::try_from(index).ok())
            .filter(|index| *index != 0)
            .and_then(|index| labels.get(index).copied())
    }

    fn mapped(value: Option<&str>, pairs: &[(&str, &'static str)]) -> Option<&'static str> {
        value.and_then(|value| {
            pairs
                .iter()
                .find(|(label, _)| *label == value)
                .map(|(_, mapped)| *mapped)
        })
    }

    fn build_filters() -> Vec<Filter> {
        let select = |name: &str, values: &[&'static str]| Filter::Select {
            name: name.to_owned(),
            values: values.iter().map(|label| (*label).to_owned()).collect(),
            default: 0,
        };
        vec![
            select("Tipo", TYPES),
            select("Estado", STATUSES),
            select("Clasificación de contenido", RATINGS),
            select("Género", GENRE_LABELS),
        ]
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
impl Source for PlatinumLilyScan {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Self::build_filters())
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
        let mut series = self.fetch_series().await?;
        series.sort_by_key(|series| std::cmp::Reverse(series.bookmark_count()));
        Ok(MangasPage {
            mangas: series
                .iter()
                .map(|series| series.to_smanga(BASE_URL))
                .collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut series = self.fetch_series().await?;
        series.sort_by_key(|series| std::cmp::Reverse(series.updated_at_millis()));
        Ok(MangasPage {
            mangas: series
                .iter()
                .map(|series| series.to_smanga(BASE_URL))
                .collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let series = self.fetch_series().await?;
        let mut type_state = None;
        let mut status_state = None;
        let mut rating_state = None;
        let mut genre_state = None;
        for change in filters {
            match change.position {
                0 => type_state = change.select_state,
                1 => status_state = change.select_state,
                2 => rating_state = change.select_state,
                3 => genre_state = change.select_state,
                _ => {}
            }
        }
        let kind = Self::mapped(
            Self::select(type_state, TYPES),
            &[
                ("Manga", "MANGA"),
                ("Manhwa", "MANHWA"),
                ("Manhua", "MANHUA"),
                ("Doujinshi", "DOUJINSHI"),
                ("One-Shot", "ONE_SHOT"),
            ],
        );
        let status = Self::mapped(
            Self::select(status_state, STATUSES),
            &[
                ("Publicándose", "ONGOING"),
                ("Finalizado", "COMPLETED"),
                ("Hiatus", "HIATUS"),
            ],
        );
        let rating = Self::mapped(
            Self::select(rating_state, RATINGS),
            &[
                ("Seguro", "SAFE"),
                ("Sugestivo", "SUGGESTIVE"),
                ("NSFW", "NSFW"),
            ],
        );
        let genre = Self::select(genre_state, GENRE_LABELS);
        let mut matched: Vec<&SeriesDto> = series
            .iter()
            .filter(|series| {
                let match_query = query.trim().is_empty() || series.matches_query(query);
                match_query && series.matches(kind, status, rating, genre)
            })
            .collect();
        matched.sort_by_key(|series| std::cmp::Reverse(series.updated_at_millis()));
        Ok(MangasPage {
            mangas: matched
                .into_iter()
                .map(|series| series.to_smanga(BASE_URL))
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
        let series = self.fetch_series_by_slug(&manga.url).await?;
        let chapters = series.chapters.as_ref().map_or_else(Vec::new, |chapters| {
            chapters
                .iter()
                .filter(|chapter| !chapter.id.is_empty())
                .map(|chapter| chapter.to_schapter(&series.slug))
                .collect()
        });
        Ok(MangaUpdate {
            manga: series.to_smanga(BASE_URL),
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/series/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                let slug = chapter
                    .url
                    .split_once('#')
                    .map_or(chapter.url.as_str(), |(slug, _)| slug);
                Some(format!("{BASE_URL}/series/{slug}"))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (slug, chapter_id) = chapter
            .url
            .split_once('#')
            .map_or((chapter.url.as_str(), ""), |(slug, id)| (slug, id));
        let series = self.fetch_series_by_slug(slug).await?;
        let found: Option<&ChapterDto> = series
            .chapters
            .as_ref()
            .and_then(|chapters| chapters.iter().find(|chapter| chapter.id == chapter_id));
        let series_chapter =
            found.ok_or_else(|| SourceError::Other("Capítulo no encontrado".to_owned()))?;
        Ok(series_chapter
            .pages
            .as_ref()
            .map_or_else(Vec::new, |pages| {
                pages
                    .iter()
                    .enumerate()
                    .map(|(index, page)| Page {
                        index: i32::try_from(index).unwrap_or(i32::MAX),
                        url: String::new(),
                        image_url: Some(format!("{BASE_URL}{}", page.image_url)),
                        music_key: None,
                    })
                    .collect()
            }))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_series_urls_join_the_slug_verbatim() {
        assert_eq!(
            PlatinumLilyScan::series_url("please-bully-me"),
            "https://platinumlilyscan.com/api/series/please-bully-me"
        );
        assert_eq!(
            PlatinumLilyScan::series_url("/zzzz-missing"),
            "https://platinumlilyscan.com/api/series//zzzz-missing"
        );
    }

    #[test]
    fn select_states_map_to_api_values() {
        assert_eq!(PlatinumLilyScan::select(None, TYPES), None);
        assert_eq!(PlatinumLilyScan::select(Some(0), TYPES), None);
        assert_eq!(PlatinumLilyScan::select(Some(1), TYPES), Some("Manga"));
        assert_eq!(PlatinumLilyScan::select(Some(5), TYPES), Some("One-Shot"));
        assert_eq!(PlatinumLilyScan::select(Some(9), TYPES), None);
        assert_eq!(
            PlatinumLilyScan::mapped(Some("Manhua"), &[("Manhua", "MANHUA")]),
            Some("MANHUA")
        );
    }
}
